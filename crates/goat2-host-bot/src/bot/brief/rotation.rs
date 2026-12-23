//! Session rotation policy: context budgets, cold-cache idle boundaries, and withdrawn note/memory checks.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use goat2_contracts::{BotProfile, EngineRef, ThreadCard, ThreadId, ThreadTokenUsageSnapshot};

use super::super::capabilities;
use super::super::notes;
use super::{
    SessionRecord, UsageMark, current_standing_notes, identity_section,
    l1_delivered_bot_memory_lines, line_digest, line_digests, read_record, rules_fingerprint,
};
use crate::bot::HostBots as _;
use crate::core::Host;

/// A bot session this long without a run has lost its prompt cache anyway: the engine idle
/// stop has ended its process. Changed notes are taken in then.
pub const NOTES_IDLE_ABSORB: Duration =
    Duration::from_secs(goat2_contracts::limits::ENGINE_IDLE_STOP_SECS);
/// A session briefed this long ago takes changed notes in on its next message even when it is
/// busy all day.
pub const NOTES_DAILY_ABSORB: Duration = Duration::from_secs(24 * 60 * 60);

/// Hook (a bot session thread's run ended): the idle clock for [deferred_rotation_due] starts.
pub fn note_activity(host: &Host, thread: &ThreadId, at: DateTime<Utc>) {
    host.bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .last_active
        .insert(thread.clone(), at);
}

/// Tokens v1 keeps free below the compaction point (`SESSION_CONTEXT_RESERVE_TOKENS`).
pub const CONTEXT_RESERVE_TOKENS: u64 = 8_192;
/// The share of a known context window a bot session may fill.
pub const CONTEXT_BUDGET_RATIO: f64 = 0.70;
/// The most a bot session holds, however large its window (owner 2026-12-07: keeps a bot's
/// replies fast and sharp on 1M-token models).
pub const CONTEXT_BUDGET_CAP: u64 = 200_000;
/// The most a bot session holds when its window is unknown.
pub const CONTEXT_BUDGET_UNKNOWN_WINDOW: u64 = 150_000;
/// A session idle this long has lost its prompt cache: the engine idle stop ended its process.
pub const CONTEXT_IDLE_COLD: Duration =
    Duration::from_secs(goat2_contracts::limits::ENGINE_IDLE_STOP_SECS);
/// Below this a cold session is cheaper to resume than to rebrief: kept.
pub const IDLE_COLD_FLOOR_TOKENS: u64 = 40_000;
/// Or this share of a known window, whichever is lower.
pub const IDLE_COLD_FLOOR_RATIO: f64 = 0.25;

/// The tokens a bot session may hold before it is replaced: the lowest of the agent's own
/// compaction point less [CONTEXT_RESERVE_TOKENS], [CONTEXT_BUDGET_RATIO] of the window and
/// [CONTEXT_BUDGET_CAP]; [CONTEXT_BUDGET_UNKNOWN_WINDOW] stands in for the last two when the
/// window is unknown.
pub fn context_budget(usage: &ThreadTokenUsageSnapshot) -> u64 {
    let mut budget = match usage.max_tokens.filter(|m| *m > 0) {
        Some(max) => CONTEXT_BUDGET_CAP.min((max as f64 * CONTEXT_BUDGET_RATIO) as u64),
        None => CONTEXT_BUDGET_UNKNOWN_WINDOW,
    };
    if let Some(threshold) = usage.auto_compact_threshold.filter(|t| *t > 0) {
        budget = budget.min(threshold.saturating_sub(CONTEXT_RESERVE_TOKENS));
    }
    budget
}

/// The context a cold session must hold to be replaced rather than resumed.
pub fn idle_cold_floor(usage: &ThreadTokenUsageSnapshot) -> u64 {
    match usage.max_tokens.filter(|m| *m > 0) {
        Some(max) => IDLE_COLD_FLOOR_TOKENS.min((max as f64 * IDLE_COLD_FLOOR_RATIO) as u64),
        None => IDLE_COLD_FLOOR_TOKENS,
    }
}

/// Whether the session's own context asks for a fresh session before the next message (v1
/// sessionRotationDue): `context_budget` when it holds [context_budget] tokens or more, busy or
/// not; `idle_cold_context` when it has idled [CONTEXT_IDLE_COLD] since `idle_since` (its cache
/// is cold) and holds [idle_cold_floor] tokens or more. A warm session under budget, and a cold
/// one with a small context, are kept. Without usage nothing is known and nothing rotates.
pub fn context_rotation_due(
    usage: Option<&ThreadTokenUsageSnapshot>,
    idle_since: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    let usage = usage?;
    if usage.used_tokens >= context_budget(usage) {
        return Some("context_budget");
    }
    let cold = idle_since.is_some_and(|since| {
        now.signed_duration_since(since)
            .to_std()
            .is_ok_and(|idle| idle >= CONTEXT_IDLE_COLD)
    });
    if cold && usage.used_tokens >= idle_cold_floor(usage) {
        return Some("idle_cold_context");
    }
    None
}

/// When the bot session last worked: its last run's end as this host saw it, else (after a
/// restart) the thread's `latestRunCompletedAt`, never earlier than the session's brief.
fn idle_since(
    host: &Host,
    bot: &BotProfile,
    card: Option<&ThreadCard>,
    started_at: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    if let Some(at) = last_active(host, &bot.session_thread_id) {
        return Some(at);
    }
    let finished = card
        .and_then(|c| c.latest_run_completed_at.as_deref())
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc));
    match (finished, started_at) {
        (Some(f), Some(s)) => Some(f.max(s)),
        (f, s) => f.or(s),
    }
}

/// The session's usage as the card shows it, unless it is still the usage the session was
/// briefed with (the previous session's).
pub(crate) fn session_usage<'a>(
    card: Option<&'a ThreadCard>,
    record: &SessionRecord,
) -> Option<&'a ThreadTokenUsageSnapshot> {
    let usage = card?.context_usage.as_deref()?;
    (record.usage_at_brief.as_ref() != Some(&UsageMark::of(usage))).then_some(usage)
}

fn last_active(host: &Host, thread: &ThreadId) -> Option<DateTime<Utc>> {
    host.bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .last_active
        .get(thread)
        .copied()
}

/// Whether a session whose notes changed may be replaced now, without throwing away a warm
/// prompt cache: idle at least [NOTES_IDLE_ABSORB] since its last run ended (or since it was
/// briefed, when this host has seen no run of it: a restarted host restarted its engine too),
/// or briefed at least [NOTES_DAILY_ABSORB] ago. A session whose brief time is unknown is
/// replaced (the safe side: its notes are known to be stale, and a busy session would otherwise
/// never reach either boundary).
pub fn deferred_rotation_due(
    started_at: Option<DateTime<Utc>>,
    last_active: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    let at_least = |since: DateTime<Utc>, d: Duration| {
        now.signed_duration_since(since)
            .to_std()
            .is_ok_and(|age| age >= d)
    };
    let Some(started_at) = started_at else {
        return Some("notes_unknown_age");
    };
    if at_least(last_active.unwrap_or(started_at), NOTES_IDLE_ABSORB) {
        return Some("notes_idle");
    }
    if at_least(started_at, NOTES_DAILY_ABSORB) {
        return Some("notes_daily");
    }
    None
}

/// The bot-memory lines of a rendered `<goat_memory>` block (the same section
/// `delivered_bot_memory_lines` reads: the bot slot is the block's last section).
fn bot_lines_in_l1(rendered: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut in_bot_section = false;
    for line in rendered.lines() {
        if line.starts_with("## Bot Memory (") {
            in_bot_section = true;
            continue;
        }
        if !in_bot_section {
            continue;
        }
        if line.starts_with("</goat_memory") {
            break;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with("... [truncated:")
        {
            lines.push(trimmed.to_owned());
        }
    }
    lines
}

/// Where the actor keeps a session's frozen L1 (`goat2_host_memory` context.rs
/// `persist_session_memory_state`: `<memory_root>/.sessions/<slug>.json`).
pub(super) const SESSION_MEMORY_DIR: &str = ".sessions";

/// The bot-memory lines the engine session `engine_ref` was actually started with: read from
/// the frozen L1 the actor persisted for it (the block a resume reuses), so a forget between
/// the engine start and the brief is still seen. Some(empty) when that session got no L1; None
/// when no frozen state for this session is on disk: the actor writes it at every engine start
/// and after every turn, so it is missing only when that write failed or has not landed, and
/// then what the session holds is unknown ([rotation_reason_at] fails closed).
fn frozen_session_bot_lines(
    host: &Host,
    bot: &BotProfile,
    engine_ref: &EngineRef,
) -> Option<Vec<String>> {
    let root = host.memory_service().memory_root();
    let rel = std::path::Path::new(SESSION_MEMORY_DIR).join(format!(
        "{}.json",
        goat2_memory::paths::sanitize_slug(bot.session_thread_id.as_str())
    ));
    let path = goat2_memory::paths::resolve_no_symlinks(root, &rel).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let state: crate::memory::context::PersistedSessionMemoryState =
        serde_json::from_slice(&bytes).ok()?;
    if &state.engine_ref != engine_ref {
        return None;
    }
    Some(
        state
            .frozen_l1
            .map(|l1| bot_lines_in_l1(&l1.rendered))
            .unwrap_or_default(),
    )
}

/// Whether a bot-memory line of the session's frozen L1 is no longer delivered (forgotten,
/// deleted, edited, or memory turned off for the bot).
fn memory_withdrawn(host: &Host, bot: &BotProfile, frozen: &[String]) -> bool {
    let sent = line_digests(frozen.iter().map(String::as_str));
    if sent.is_empty() {
        return false;
    }
    let now: HashSet<String> = l1_delivered_bot_memory_lines(host, bot)
        .iter()
        .map(|l| line_digest(l))
        .collect();
    sent.iter().any(|d| !now.contains(d))
}

/// [line_digest] of the bot's notes in force now (corrections applied); None when the notes
/// cannot be read.
pub(super) fn notes_in_force(host: &Host, bot: &BotProfile) -> Option<HashSet<String>> {
    notes_now(host, bot).map(|(in_force, _)| in_force)
}

/// [line_digest] of the bot's note lines now: those in force and those a correction replaced;
/// None when the notes cannot be read.
fn notes_now(host: &Host, bot: &BotProfile) -> Option<(HashSet<String>, HashSet<String>)> {
    let path = notes::resolved_notes_path(&host.options().data_dir, bot.bot_id.as_str());
    let tail = notes::read_tail(&path).ok()?;
    let mut in_force = HashSet::new();
    let mut replaced = HashSet::new();
    for line in tail.map(|t| notes::parse_lines(&t)).unwrap_or_default() {
        let digest = line_digest(&line.raw);
        if line.replaced_by.is_none() {
            in_force.insert(digest);
        } else {
            replaced.insert(digest);
        }
    }
    Some((in_force, replaced))
}

/// Whether a note the session was given is no longer in force (deleted, or replaced by a
/// correction): a note of the brief (record digests; an older record compares its standing
/// notes) no longer in force, or a line of the session's frozen L1 that was in force there and
/// is replaced by a correction now (a frozen line deleted or edited is [memory_withdrawn]'s).
/// A failed read never rotates (v1 sessionRotationReason).
pub(super) fn notes_withdrawn(
    host: &Host,
    bot: &BotProfile,
    record: &SessionRecord,
    frozen: &[String],
) -> bool {
    let Some((in_force, replaced)) = notes_now(host, bot) else {
        return false;
    };
    let sent = match &record.delivered_notes {
        Some(sent) => sent.clone(),
        None => line_digests(record.standing_notes.lines()),
    };
    if sent.iter().any(|d| !in_force.contains(d)) {
        return true;
    }
    notes::parse_lines(&frozen.join("\n"))
        .into_iter()
        .filter(|l| l.replaced_by.is_none())
        .map(|l| line_digest(&l.raw))
        .any(|d| replaced.contains(&d) && !in_force.contains(&d))
}

/// Why the bot's engine session must be replaced before its next message (v1
/// sessionRotationReason: profile, then notes). `engine_ref` = the session the next start
/// would resume; a session GOAT never briefed is replaced too. Identity, shared-memory
/// isolation, the standing rules and any withdrawn note or memory line rotate at once; notes
/// or memory only added wait for a natural boundary ([deferred_rotation_due]), so saving a note
/// keeps the live prompt cache.
pub fn rotation_reason(
    host: &Host,
    bot: &BotProfile,
    engine_ref: Option<&EngineRef>,
) -> Option<&'static str> {
    rotation_reason_at(host, bot, engine_ref, Utc::now())
}

/// [rotation_reason] at `now` (tests pass a fixed clock).
pub fn rotation_reason_at(
    host: &Host,
    bot: &BotProfile,
    engine_ref: Option<&EngineRef>,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    let engine_ref = engine_ref?;
    let Some(record) = read_record(host, bot) else {
        return Some("unbriefed");
    };
    if record.engine_ref.as_ref() != Some(engine_ref) {
        return Some("unbriefed");
    }
    let card = host.store().card(&bot.session_thread_id);
    let started_at = DateTime::parse_from_rfc3339(&record.started_at)
        .ok()
        .map(|t| t.with_timezone(&Utc));
    let idle_since = idle_since(host, bot, card.as_ref(), started_at);
    // v1 order: the session's cache and context first.
    if let Some(why) = context_rotation_due(session_usage(card.as_ref(), &record), idle_since, now)
    {
        return Some(why);
    }
    let recorded_caps = record.capabilities.unwrap_or_else(|| {
        let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
        caps.personal_memory = !record.exclude_shared_memory;
        caps
    });
    if record.identity != identity_section(bot)
        || record.default_work_machine_id != bot.default_work_machine_id
        || record.exclude_shared_memory != bot.exclude_shared_memory
        || record.final_confirm != bot.final_confirm
        || recorded_caps != capabilities::effective_bot_capabilities(bot)
        || record.capabilities_explicit.unwrap_or(false) != bot.capabilities.is_some()
        || record.tools != bot.tools
    {
        return Some("profile");
    }
    if record.rules.as_deref() != Some(rules_fingerprint().as_str()) {
        return Some("rules");
    }
    let current_v2_rev =
        notes::v2_bot_memory_revision(host.memory_service().memory_root(), bot.bot_id.as_str());
    let memory_changed = current_v2_rev != record.bot_memory_revision;
    // What the session holds is its frozen L1; without it (the actor's write failed or is
    // late) a forget since the freeze cannot be ruled out, so the session is replaced.
    let Some(frozen) = frozen_session_bot_lines(host, bot, engine_ref) else {
        return Some("memory_unknown");
    };
    // Checked even when the file is unchanged: turning memory off withdraws what L1 delivered.
    if memory_withdrawn(host, bot, &frozen) {
        return Some("memory_withdrawn");
    }
    let notes_changed =
        current_standing_notes(host, bot).is_some_and(|n| n != record.standing_notes);
    if !memory_changed && !notes_changed {
        return None;
    }
    if notes_withdrawn(host, bot, &record, &frozen) {
        return Some("notes_withdrawn");
    }
    deferred_rotation_due(started_at, idle_since, now)
}
