//! Canonical GOAT Bot thread visibility, observation closure, running bot coding fold,
//! dispatching-bot resolution, and post-run hold window.
//!
//! Unifies iOS (`ThreadGoatBotVisibility.swift`, `ThreadListBotsFold.swift`) and Android
//! (`ThreadsBotVisibility.kt`) against `packages/goat2-client/runtime/goatBot/visibility.ts`.
//! Pure Rust, deterministic, zero I/O, zero clocks.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::partition_models::PartitionThreadStatus;
use super::thread_ref::{
    canonical_scope_key, format_host_scoped_id, machine_raw_key, parse_thread_ref, raw_thread_id,
};

/// Prefixes identifying bot conversation session threads.
pub const BOT_CONVERSATION_PREFIXES: &[&str] =
    &["goat-bot-session:", "channel-bot:", "channel-member-bot:"];

/// Prefixes identifying bot channel-worker threads (both local and remote workers).
pub const BOT_WORKER_PREFIXES: &[&str] = &["channel-worker:", "remote-channel-worker:"];

/// Prefix identifying child work threads spawned by a channel bot.
pub const CHANNEL_CHILD_WORK_PREFIX: &str = "channel-child-work:";

/// Launch origin metadata inspected by bot visibility & dispatching-bot walks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BotLaunchOrigin {
    pub kind: String,
    pub thread_id: String,
    pub environment_id: Option<String>,
    pub via: Option<String>,
    pub work_kind: Option<String>,
}

/// Bot roster entry used to collect known bot session keys and resolve dispatching bots.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BotRosterEntry {
    pub id: String,
    pub name: String,
    pub machine_id: String,
    pub active_thread_id: Option<String>,
    pub is_main: bool,
}

/// Minimal thread view required for bot visibility, observation closure, running bot coding fold,
/// and dispatching-bot resolution.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BotVisibilityThread {
    pub id: String,
    pub machine_id: String,
    pub is_archived: bool,
    pub is_pinned: bool,
    pub is_snoozed: bool,
    pub side_chat_of_thread_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub lineage_parent_thread_id: Option<String>,
    pub lineage_relationship: Option<String>,
    pub launch_origin: Option<BotLaunchOrigin>,
    /// Legacy/flat `launchedBy` string when `launch_origin` is absent (e.g. `"promotion"` or a bot thread id).
    pub launched_by: Option<String>,
    pub bot_session: bool,
    pub bot_work_kind: Option<String>,
    /// Direct bot ID attached to the thread when reported by the host/metadata.
    pub bot_id: Option<String>,
    /// Pre-classified hidden bot observation flag from wire metadata (Android parity).
    pub is_hidden_bot_observation: bool,
    pub status: PartitionThreadStatus,
    pub is_working: bool,
    pub is_waiting: bool,
    /// Active run start timestamp (ms), when running.
    pub active_run_started_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub last_prompt_at_ms: Option<i64>,
}

/// Returns true when the raw thread ID starts with a bot conversation prefix.
pub fn is_goat_bot_conversation_thread_id(id: &str) -> bool {
    let raw = raw_thread_id(id);
    BOT_CONVERSATION_PREFIXES
        .iter()
        .any(|prefix| raw.starts_with(prefix))
}

/// Returns true when the raw thread ID starts with a local or remote channel-worker prefix.
pub fn is_channel_worker_thread_id(id: &str) -> bool {
    let raw = raw_thread_id(id);
    BOT_WORKER_PREFIXES
        .iter()
        .any(|prefix| raw.starts_with(prefix))
}

/// Returns true when the raw thread ID belongs to any GOAT Bot conversation or worker thread.
pub fn is_goat_bot_thread_id(id: &str) -> bool {
    is_goat_bot_conversation_thread_id(id) || is_channel_worker_thread_id(id)
}

/// True when the user promoted the thread out of bot ownership (stops bot visibility walks).
pub fn is_promoted_bot_thread(origin_kind: Option<&str>, launched_by: Option<&str>) -> bool {
    origin_kind.is_some_and(|k| k.trim() == "promotion")
        || launched_by.is_some_and(|l| l.trim() == "promotion")
}

/// Collects normalized known bot session thread keys (both raw and host-scoped) from the live bot roster.
pub fn known_bot_session_keys(bots: &[BotRosterEntry]) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for bot in bots {
        let Some(session) = bot
            .active_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let parsed = parse_thread_ref(session, &bot.machine_id);
        if parsed.raw_thread_id.is_empty() {
            continue;
        }
        keys.insert(parsed.raw_thread_id.clone());
        if !parsed.environment_id.is_empty() {
            keys.insert(format_host_scoped_id(
                &parsed.environment_id,
                &parsed.raw_thread_id,
            ));
        }
    }
    keys
}

/// Checks whether `id` (raw, exact, or scoped to `machine_id`) matches any known bot session key.
pub fn matches_known_bot_session(
    id: &str,
    machine_id: Option<&str>,
    known: &BTreeSet<String>,
) -> bool {
    if known.is_empty() {
        return false;
    }
    if known.contains(id) {
        return true;
    }
    let raw = raw_thread_id(id);
    if !raw.is_empty() && known.contains(&raw) {
        return true;
    }
    if let Some(env) = machine_id.map(str::trim).filter(|e| !e.is_empty()) {
        let scoped = format_host_scoped_id(env, &raw);
        if known.contains(&scoped) {
            return true;
        }
    }
    false
}

/// Canonical `isGoatBotLaunch`: true when a thread was launched by GOAT Bot (excluding `delegate_task`
/// and user promotions). Checks both conversation and worker prefixes (including `remote-channel-worker:`).
pub fn is_goat_bot_launch(
    origin: Option<&BotLaunchOrigin>,
    launched_by: Option<&str>,
    fallback_machine_id: Option<&str>,
    known_bot_sessions: &BTreeSet<String>,
) -> bool {
    if let Some(origin) = origin {
        if origin.kind != "launch" || origin.via.as_deref() == Some("delegate_task") {
            return false;
        }
        if origin
            .work_kind
            .as_deref()
            .is_some_and(|w| !w.trim().is_empty())
        {
            return true;
        }
        let target_machine = origin
            .environment_id
            .as_deref()
            .filter(|e| !e.trim().is_empty())
            .or(fallback_machine_id);
        return is_goat_bot_conversation_thread_id(&origin.thread_id)
            || is_channel_worker_thread_id(&origin.thread_id)
            || matches_known_bot_session(&origin.thread_id, target_machine, known_bot_sessions);
    }
    let Some(lb) = launched_by.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if lb == "promotion" {
        return false;
    }
    is_goat_bot_thread_id(lb)
        || matches_known_bot_session(lb, fallback_machine_id, known_bot_sessions)
}

/// Canonical `isGoatBotOwnWork`: bot general work, channel workers, chores, and `channel-child-work:`
/// threads launched by a bot (excluding promoted threads).
pub fn is_goat_bot_own_work(
    thread: &BotVisibilityThread,
    known_bot_sessions: &BTreeSet<String>,
) -> bool {
    if is_promoted_bot_thread(
        thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
        thread.launched_by.as_deref(),
    ) {
        return false;
    }
    if thread.bot_work_kind.as_deref() == Some("general") {
        return true;
    }
    if is_channel_worker_thread_id(&thread.id) {
        return true;
    }
    if let Some(origin) = thread.launch_origin.as_ref() {
        if origin.kind != "launch" || origin.via.as_deref() == Some("delegate_task") {
            return false;
        }
        if let Some(work_kind) = origin
            .work_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return work_kind == "chore";
        }
        return raw_thread_id(&thread.id).starts_with(CHANNEL_CHILD_WORK_PREFIX)
            && is_goat_bot_launch(
                Some(origin),
                thread.launched_by.as_deref(),
                Some(&thread.machine_id),
                known_bot_sessions,
            );
    }
    false
}

/// Canonical `isBotDispatchedWork`: any thread dispatched by a bot (`bot_work_kind != None`,
/// own work, or bot launch), excluding user-promoted threads.
pub fn is_bot_dispatched_work(
    thread: &BotVisibilityThread,
    known_bot_sessions: &BTreeSet<String>,
) -> bool {
    if is_promoted_bot_thread(
        thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
        thread.launched_by.as_deref(),
    ) {
        return false;
    }
    if thread
        .bot_work_kind
        .as_deref()
        .is_some_and(|w| !w.trim().is_empty())
    {
        return true;
    }
    if is_goat_bot_own_work(thread, known_bot_sessions) {
        return true;
    }
    is_goat_bot_launch(
        thread.launch_origin.as_ref(),
        thread.launched_by.as_deref(),
        Some(&thread.machine_id),
        known_bot_sessions,
    )
}

/// True when `thread` is a non-archived, non-side-chat, non-promoted bot coding thread with an active run.
pub fn is_running_bot_coding_thread(thread: &BotVisibilityThread) -> bool {
    if thread.is_archived
        || thread.side_chat_of_thread_id.is_some()
        || is_promoted_bot_thread(
            thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
            thread.launched_by.as_deref(),
        )
        || thread.bot_work_kind.as_deref() != Some("coding")
    {
        return false;
    }
    match thread.status {
        PartitionThreadStatus::Working
        | PartitionThreadStatus::Waiting
        | PartitionThreadStatus::Approval
        | PartitionThreadStatus::Input => true,
        PartitionThreadStatus::Ready => thread.is_working || thread.is_waiting,
        PartitionThreadStatus::Request
        | PartitionThreadStatus::Failed
        | PartitionThreadStatus::Limited => thread.is_working,
    }
}

/// Collects running (and briefly held post-run) bot coding thread IDs for the collapsible
/// `> Bots · N running` row, sorted running-first then newest timestamp DESC then scope key ASC.
///
/// When `show_bot_threads` is true, pinned non-snoozed bot coding threads stay in Pinned instead of
/// jumping into the Bots fold.
pub fn running_bot_coding_threads(
    threads: &[BotVisibilityThread],
    machine_id: Option<&str>,
    show_bot_threads: bool,
    held_thread_ids: &BTreeSet<String>,
) -> Vec<String> {
    let mut selected: Vec<(&BotVisibilityThread, bool)> = threads
        .iter()
        .filter_map(|thread| {
            if let Some(filter_machine) = machine_id
                && thread.machine_id != filter_machine
            {
                return None;
            }
            if thread.is_archived
                || thread.side_chat_of_thread_id.is_some()
                || is_promoted_bot_thread(
                    thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
                    thread.launched_by.as_deref(),
                )
                || thread.bot_work_kind.as_deref() != Some("coding")
            {
                return None;
            }
            if show_bot_threads && thread.is_pinned && !thread.is_snoozed {
                return None;
            }
            let running = is_running_bot_coding_thread(thread);
            let held = !running && held_thread_ids.contains(&thread.id);
            (running || held).then_some((thread, running))
        })
        .collect();

    selected.sort_by(|(lhs, lhs_running), (rhs, rhs_running)| {
        let l_ts = lhs
            .active_run_started_at_ms
            .or(lhs.updated_at_ms)
            .or(lhs.last_prompt_at_ms)
            .unwrap_or(i64::MIN);
        let r_ts = rhs
            .active_run_started_at_ms
            .or(rhs.updated_at_ms)
            .or(rhs.last_prompt_at_ms)
            .unwrap_or(i64::MIN);
        rhs_running
            .cmp(lhs_running)
            .then_with(|| r_ts.cmp(&l_ts))
            .then_with(|| {
                canonical_scope_key(&lhs.machine_id, &lhs.id)
                    .cmp(&canonical_scope_key(&rhs.machine_id, &rhs.id))
            })
            .then_with(|| lhs.id.cmp(&rhs.id))
    });

    selected
        .into_iter()
        .map(|(thread, _)| thread.id.clone())
        .collect()
}

struct RawThreadLookup<'a> {
    loaded_ids: HashSet<&'a str>,
    by_machine_raw: HashMap<String, &'a str>,
    unique_by_raw: HashMap<String, Option<&'a str>>,
}

impl<'a> RawThreadLookup<'a> {
    fn new(threads: &'a [BotVisibilityThread]) -> Self {
        let mut loaded_ids = HashSet::with_capacity(threads.len());
        let mut by_machine_raw = HashMap::with_capacity(threads.len());
        let mut unique_by_raw: HashMap<String, Option<&'a str>> =
            HashMap::with_capacity(threads.len());
        for thread in threads {
            loaded_ids.insert(thread.id.as_str());
            let raw = raw_thread_id(&thread.id);
            by_machine_raw
                .entry(machine_raw_key(&thread.machine_id, &raw))
                .or_insert(thread.id.as_str());
            unique_by_raw
                .entry(raw)
                .and_modify(|slot| {
                    if *slot != Some(thread.id.as_str()) {
                        *slot = None;
                    }
                })
                .or_insert(Some(thread.id.as_str()));
        }
        Self {
            loaded_ids,
            by_machine_raw,
            unique_by_raw,
        }
    }

    fn resolve_loaded(&self, machine_id: &str, target_id: &str) -> Option<&'a str> {
        if let Some(&exact) = self.loaded_ids.get(target_id) {
            return Some(exact);
        }
        let parsed = parse_thread_ref(target_id, machine_id);
        let env = if parsed.environment_id.is_empty() {
            machine_id
        } else {
            parsed.environment_id.as_str()
        };
        if let Some(&hit) = self
            .by_machine_raw
            .get(&machine_raw_key(env, &parsed.raw_thread_id))
        {
            return Some(hit);
        }
        if env != machine_id
            && let Some(&hit) = self
                .by_machine_raw
                .get(&machine_raw_key(machine_id, &parsed.raw_thread_id))
        {
            return Some(hit);
        }
        self.unique_by_raw
            .get(&parsed.raw_thread_id)
            .copied()
            .flatten()
    }

    fn parent_key(&self, machine_id: &str, target_id: &str) -> String {
        if let Some(loaded) = self.resolve_loaded(machine_id, target_id) {
            return loaded.to_owned();
        }
        let parsed = parse_thread_ref(target_id, machine_id);
        let env = if parsed.environment_id.is_empty() {
            machine_id
        } else {
            parsed.environment_id.as_str()
        };
        machine_raw_key(env, &parsed.raw_thread_id)
    }
}

/// Computes the exact set of loaded thread IDs to exclude from Priority, Threads, Working,
/// Snoozed, and Settled in browse mode:
/// 1. Every thread currently in `folded_bot_thread_ids` (`> Bots · N running`) plus its non-promoted
///    subagent/delegated descendants (always excluded even when `hides_observation_threads == false`).
/// 2. When `hides_observation_threads == true`, every bot conversation, bot-dispatched thread,
///    and non-promoted subagent/launched/side-chat descendant below them (stopping at `"promotion"`).
pub fn hidden_bot_thread_ids(
    threads: &[BotVisibilityThread],
    known_bot_sessions: &BTreeSet<String>,
    hides_observation_threads: bool,
    folded_bot_thread_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    if threads.is_empty() {
        return BTreeSet::new();
    }
    let lookup = RawThreadLookup::new(threads);

    // 1. Folded `Bots · N running` threads + their non-promoted subagent/delegated descendants.
    let mut folded: BTreeSet<String> = folded_bot_thread_ids
        .iter()
        .filter(|id| lookup.loaded_ids.contains(id.as_str()))
        .cloned()
        .collect();

    if !folded.is_empty() {
        let mut agent_children: HashMap<String, Vec<&str>> = HashMap::new();
        for thread in threads {
            if is_promoted_bot_thread(
                thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
                thread.launched_by.as_deref(),
            ) {
                continue;
            }
            if let Some(parent) = thread
                .parent_thread_id
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                && let Some(resolved) = lookup.resolve_loaded(&thread.machine_id, parent)
            {
                agent_children
                    .entry(resolved.to_owned())
                    .or_default()
                    .push(thread.id.as_str());
            }
            if thread.lineage_relationship.as_deref() == Some("subagent")
                && let Some(parent) = thread
                    .lineage_parent_thread_id
                    .as_deref()
                    .filter(|p| !p.trim().is_empty())
                && let Some(resolved) = lookup.resolve_loaded(&thread.machine_id, parent)
            {
                agent_children
                    .entry(resolved.to_owned())
                    .or_default()
                    .push(thread.id.as_str());
            }
            if let Some(origin) = thread.launch_origin.as_ref()
                && origin.kind == "launch"
                && origin.via.as_deref() == Some("delegate_task")
            {
                let env = origin
                    .environment_id
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .unwrap_or(&thread.machine_id);
                if let Some(resolved) = lookup.resolve_loaded(env, &origin.thread_id) {
                    agent_children
                        .entry(resolved.to_owned())
                        .or_default()
                        .push(thread.id.as_str());
                }
            }
        }
        let mut stack: Vec<String> = folded.iter().cloned().collect();
        while let Some(current) = stack.pop() {
            if let Some(kids) = agent_children.get(&current) {
                for &kid in kids {
                    if folded.insert(kid.to_owned()) {
                        stack.push(kid.to_owned());
                    }
                }
            }
        }
    }

    if !hides_observation_threads {
        return folded;
    }

    // 2. Full observation closure (`visibility.ts:186-225`).
    let mut seeds = folded;
    let mut children_by_parent: HashMap<String, Vec<&str>> = HashMap::new();

    for thread in threads {
        let promoted = is_promoted_bot_thread(
            thread.launch_origin.as_ref().map(|o| o.kind.as_str()),
            thread.launched_by.as_deref(),
        );
        let is_bot_seed = is_goat_bot_conversation_thread_id(&thread.id)
            || thread.bot_session
            || (!promoted && thread.is_hidden_bot_observation)
            || matches_known_bot_session(&thread.id, Some(&thread.machine_id), known_bot_sessions)
            || is_bot_dispatched_work(thread, known_bot_sessions);
        if is_bot_seed {
            seeds.insert(thread.id.clone());
            continue;
        }
        if promoted {
            continue;
        }

        let mut parents: Vec<(&str, &str)> = Vec::with_capacity(4);
        if let Some(parent) = thread
            .parent_thread_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            parents.push((&thread.machine_id, parent));
        }
        if let Some(lineage_parent) = thread
            .lineage_parent_thread_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            && thread.lineage_parent_thread_id != thread.parent_thread_id
            && thread.lineage_relationship.as_deref() != Some("fork")
        {
            parents.push((&thread.machine_id, lineage_parent));
        }
        if let Some(origin) = thread.launch_origin.as_ref()
            && origin.kind == "launch"
            && !origin.thread_id.trim().is_empty()
        {
            let env = origin
                .environment_id
                .as_deref()
                .filter(|e| !e.trim().is_empty())
                .unwrap_or(&thread.machine_id);
            parents.push((env, &origin.thread_id));
        }
        if let Some(main_thread) = thread
            .side_chat_of_thread_id
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            parents.push((&thread.machine_id, main_thread));
        }

        for (parent_machine, parent_target) in parents {
            let key = lookup.parent_key(parent_machine, parent_target);
            if !lookup.loaded_ids.contains(key.as_str())
                && (is_goat_bot_thread_id(parent_target)
                    || matches_known_bot_session(
                        parent_target,
                        Some(parent_machine),
                        known_bot_sessions,
                    ))
            {
                seeds.insert(key.clone());
            }
            children_by_parent
                .entry(key)
                .or_default()
                .push(thread.id.as_str());
        }
    }

    let mut hidden: HashSet<String> = seeds.iter().cloned().collect();
    let mut stack: Vec<String> = seeds.into_iter().collect();
    while let Some(current) = stack.pop() {
        if let Some(kids) = children_by_parent.get(&current) {
            for &kid in kids {
                if hidden.insert(kid.to_owned()) {
                    stack.push(kid.to_owned());
                }
            }
        }
    }

    hidden
        .into_iter()
        .filter(|id| lookup.loaded_ids.contains(id.as_str()))
        .collect()
}
