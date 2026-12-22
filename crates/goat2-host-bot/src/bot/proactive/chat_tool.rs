//! `bot.proactive_update`: the person controls what the main bot sends on its own by telling it so in
//! chat, and the host's saved settings change. Nothing depends on the bot remembering a promise.
//!
//! `proactiveBot` is a person's setting. This path is its one other writer. It answers only in the
//! main bot's own chat, in a run whose every message the person wrote in a GOAT client. Anything it
//! cannot tell is refused. It never adds, turns on or unmutes a Slack or Discord channel.

use std::collections::BTreeSet;

use goat2_contracts::{
    BotId, BotProfile, InputId, LogEvent, ProactiveBotSettings, ProactiveLevel,
    ProactiveSourceKind, ThreadKind,
};
use goat2_host_core::core::Host;
use goat2_host_ports::connectors::provenance::is_person_composed_input;
use serde_json::json;

use super::engine::{now_ms, publish_status_change};
use super::scheduler::{next_morning_briefing_slot, resolve_timezone};
use super::silence::add_mute;
use crate::api::{
    BotProactiveUpdateArgs, Caller, ErrorCode, ProactiveMuteKind as Kind, ProactiveMuteTarget,
    SurfaceResult,
};
use crate::bot::HostBots;
use crate::bot::guards::{self, reply_sink};

const INPUT_PAGES: usize = 8;
const PAGE: usize = 500;
const HOUR_MS: i64 = 3_600_000;
/// The longest pause with an end. A longer stop is "turn off".
const MAX_PAUSE_HOURS: u32 = 24 * 30;

fn refused(reason: &'static str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::PermissionDenied, reason, message, false)
}

fn main_bot(host: &Host) -> Option<BotProfile> {
    crate::bot::pool::mapped_main(host)
        .or_else(|| {
            (!crate::bot::pool::automatic(host))
                .then(|| host.bot(&BotId::from("goat")))
                .flatten()
        })
        .filter(|bot| bot.archived_at.is_none())
}

/// Every message this run carries, steered ones included, was written by the person.
fn only_the_person_spoke(host: &Host, caller: &Caller) -> bool {
    let Some(fold) = host.store().fold(&caller.thread_id) else {
        return false;
    };
    if fold.active_run_id.as_ref() != Some(&caller.run_id) || fold.active_run_input_ids.is_empty() {
        return false;
    }
    let steers_ok = fold.steered_inputs.iter().all(|q| {
        is_person_composed_input(
            &q.source,
            q.created_by.as_ref(),
            q.sender_thread_id.as_ref(),
            q.creation_source.as_ref(),
        )
    });
    if !steers_ok {
        return false;
    }
    let mut wanted: BTreeSet<InputId> = fold.active_run_input_ids.iter().cloned().collect();
    let mut before = match host.store().last_seq(&caller.thread_id) {
        Some(last) => last + 1,
        None => return false,
    };
    for _ in 0..INPUT_PAGES {
        let Ok((lines, _)) = host.store().read_page(&caller.thread_id, before, PAGE) else {
            return false;
        };
        let Some(first) = lines.first().map(|l| l.seq) else {
            return false;
        };
        for line in &lines {
            if let LogEvent::InputAccepted(input) = &line.event
                && wanted.contains(&input.input_id)
            {
                if !is_person_composed_input(
                    &input.from,
                    input.created_by.as_ref(),
                    input.sender_thread_id.as_ref(),
                    input.creation_source.as_ref(),
                ) {
                    return false;
                }
                wanted.remove(&input.input_id);
            }
        }
        if wanted.is_empty() {
            return true;
        }
        before = first;
    }
    false
}

fn may_call(host: &Host, caller: &Caller) -> Result<(), SurfaceResult> {
    let main = main_bot(host);
    if caller.kind != ThreadKind::Bot
        || main.is_none_or(|bot| bot.session_thread_id != caller.thread_id)
    {
        return Err(refused(
            "not_main_bot",
            "only the main bot, in its own chat with the person, can change proactive messages",
        ));
    }
    if !reply_sink::may_deliver(
        host,
        &caller.run_id,
        reply_sink::DeliveryTarget::PersonalMemory,
    ) || guards::is_firing(host, &caller.run_id)
        || !only_the_person_spoke(host, caller)
    {
        return Err(refused(
            "not_a_persons_request",
            "this run was not started by the person's own message alone; ask them to say it in this chat, or to use Settings > Proactive",
        ));
    }
    Ok(())
}

fn repo_slug(raw: &str) -> Option<String> {
    let path = raw
        .trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit_once("://")
        .map_or(raw.trim(), |(_, rest)| {
            rest.split_once('/').map_or("", |(_, path)| path)
        })
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let part = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let (owner, name) = path.split_once('/')?;
    (part(owner) && part(name)).then(|| format!("{owner}/{name}"))
}

/// The id the harvesters compare, from what the person may have called it.
fn source_id(
    host: &Host,
    source: Kind,
    raw: &str,
) -> Result<(ProactiveSourceKind, String), String> {
    let raw = raw.trim();
    let channel = |kind, prefix: &str| {
        let id = raw.strip_prefix(prefix).unwrap_or(raw);
        (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
            .then(|| (kind, format!("{prefix}{id}")))
            .ok_or_else(|| "id must be the channel's ID, not its name".to_owned())
    };
    match source {
        Kind::Repo => repo_slug(raw)
            .map(|repo| (ProactiveSourceKind::Github, repo))
            .ok_or_else(|| "id must be owner/repo".into()),
        Kind::Slack => channel(ProactiveSourceKind::Slack, "slack:"),
        Kind::Discord => channel(ProactiveSourceKind::Discord, "discord:"),
        Kind::Project => {
            let projects = host
                .forge_state()
                .projects()
                .as_ref()
                .map(|p| p.list(false))
                .unwrap_or_default();
            let mut named = projects
                .iter()
                .filter(|p| p.id.as_str() == raw || p.title.as_str().eq_ignore_ascii_case(raw));
            match (named.next(), named.next()) {
                (Some(p), None) => Ok((ProactiveSourceKind::Threads, p.id.as_str().to_owned())),
                (Some(_), Some(_)) => {
                    Err("more than one project has that name; use its id from project.list".into())
                }
                (None, _) => Err("no project has that id or name; see project.list".into()),
            }
        }
    }
}

/// `2026-12-23T09:00` in the briefing's timezone, or a time that carries its own offset.
fn instant(raw: &str, timezone: Option<&str>) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(at) = raw.parse::<jiff::Timestamp>() {
        return Some(at.as_millisecond());
    }
    let local: jiff::civil::DateTime = raw.parse().ok()?;
    let at = resolve_timezone(timezone).0.to_timestamp(local).ok()?;
    Some(at.as_millisecond())
}

fn local_time(at_ms: i64, timezone: Option<&str>) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(at_ms).ok()?;
    let local = resolve_timezone(timezone).0.to_datetime(at);
    Some(local.strftime("%a %Y-%m-%d %H:%M").to_string())
}

/// What the settings let through: the morning briefing, and messages during the day.
fn sends(s: &ProactiveBotSettings) -> (bool, bool) {
    let on = s.enabled && s.proactivity_level != ProactiveLevel::Off;
    (
        on && s.morning_briefing_enabled,
        on && s.contextual_nudges_enabled && s.proactivity_level != ProactiveLevel::BriefingsOnly,
    )
}

/// A channel is read only because a person listed it in Settings, whatever else changes here.
fn channels_widened(before: &ProactiveBotSettings, after: &ProactiveBotSettings) -> bool {
    let (b, a) = (&before.sources, &after.sources);
    a.slack_enabled != b.slack_enabled
        || a.slack_channel_ids != b.slack_channel_ids
        || a.discord_enabled != b.discord_enabled
        || a.discord_channel_ids != b.discord_channel_ids
        || !before
            .muted_channels
            .iter()
            .all(|m| after.muted_channels.contains(m))
}

/// Checked arguments: ids as the harvesters compare them, a pause as its end.
#[derive(Debug, Default)]
struct Change {
    args: BotProactiveUpdateArgs,
    pause_until_ms: Option<i64>,
    mute: Option<(ProactiveSourceKind, String)>,
    unmute: Option<(ProactiveSourceKind, String)>,
}

fn change_of(host: &Host, args: BotProactiveUpdateArgs, now: i64) -> Result<Change, String> {
    if args == BotProactiveUpdateArgs::default() {
        return Err("name at least one thing to change".into());
    }
    let pauses = [
        args.paused.is_some(),
        args.pause_hours.is_some(),
        args.pause_until.is_some(),
    ];
    if pauses.iter().filter(|given| **given).count() > 1 {
        return Err("give only one of paused, pauseHours and pauseUntil".into());
    }
    let timezone = host.settings_store().get().proactive_bot.timezone;
    let longest = now + i64::from(MAX_PAUSE_HOURS) * HOUR_MS;
    let pause_until_ms = match (args.pause_hours, args.pause_until.as_deref()) {
        (Some(hours), _) => Some(now.saturating_add(i64::from(hours) * HOUR_MS)),
        (None, Some(raw)) => Some(
            instant(raw, timezone.as_deref())
                .ok_or("pauseUntil must be a time such as 2026-12-23T09:00")?,
        ),
        (None, None) => None,
    };
    if pause_until_ms.is_some_and(|until| until <= now || until > longest) {
        return Err(format!(
            "a pause ends within {MAX_PAUSE_HOURS} hours from now; for longer, set paused to true"
        ));
    }
    if args.morning_weekdays.as_ref().is_some_and(Vec::is_empty) {
        return Err(
            "morningWeekdays needs a day; to stop them set morningBriefing to false".into(),
        );
    }
    let target = |t: &Option<ProactiveMuteTarget>| {
        t.as_ref()
            .map(|t| source_id(host, t.source, &t.id))
            .transpose()
    };
    if matches!(&args.unmute, Some(t) if matches!(t.source, Kind::Slack | Kind::Discord)) {
        return Err(
            "only a person can unmute a Slack or Discord channel, in Settings > Proactive".into(),
        );
    }
    let (mute, unmute) = (target(&args.mute)?, target(&args.unmute)?);
    Ok(Change {
        args,
        pause_until_ms,
        mute,
        unmute,
    })
}

fn mutes(s: &mut ProactiveBotSettings, kind: ProactiveSourceKind) -> &mut Vec<String> {
    match kind {
        ProactiveSourceKind::Threads => &mut s.muted_projects,
        ProactiveSourceKind::Github => &mut s.muted_repos,
        ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => &mut s.muted_channels,
    }
}

/// `current` with the change. Only the fields the person spoke about move, except that "turn on"
/// also ends a pause and leaves at least the morning briefing on, or it would do nothing.
fn apply(current: &ProactiveBotSettings, change: &Change) -> Result<ProactiveBotSettings, String> {
    let args = &change.args;
    let mut next = current.clone();
    let set = |to: &mut bool, value: Option<bool>| *to = value.unwrap_or(*to);
    set(&mut next.enabled, args.enabled);
    set(&mut next.morning_briefing_enabled, args.morning_briefing);
    set(&mut next.contextual_nudges_enabled, args.nudges);
    set(&mut next.sources.threads_enabled, args.threads);
    set(&mut next.sources.github_enabled, args.github);
    if let Some(level) = args.level {
        next.proactivity_level = level;
    }
    if let Some(time) = &args.morning_time {
        next.morning_briefing_time = time.trim().to_owned();
    }
    if let Some(days) = &args.morning_weekdays {
        next.morning_briefing_weekdays = days.clone();
        next.morning_briefing_weekdays.sort_unstable();
        next.morning_briefing_weekdays.dedup();
    }
    let turned_on = args.enabled == Some(true);
    if let Some(paused) = args.paused.or(turned_on.then_some(false)) {
        next.paused = paused;
        next.paused_until_ms = None;
    }
    if let Some(until) = change.pause_until_ms {
        next.paused = false;
        next.paused_until_ms = Some(until);
    }
    if turned_on {
        if args.level.is_none() && next.proactivity_level == ProactiveLevel::Off {
            next.proactivity_level = ProactiveLevel::Balanced;
        }
        if args.morning_briefing.is_none() && sends(&next) == (false, false) {
            next.morning_briefing_enabled = true;
        }
    }
    if let Some((kind, id)) = &change.mute {
        add_mute(mutes(&mut next, *kind), id)?;
    }
    if let Some((kind, id)) = &change.unmute {
        mutes(&mut next, *kind).retain(|m| !m.eq_ignore_ascii_case(id));
    }
    next.validate()?;
    if channels_widened(current, &next) {
        return Err("Slack and Discord channels can only be opened by a person in Settings".into());
    }
    Ok(next)
}

pub async fn proactive_update(
    host: &Host,
    caller: &Caller,
    args: BotProactiveUpdateArgs,
) -> SurfaceResult {
    if let Err(denied) = may_call(host, caller) {
        return denied;
    }
    let change = match change_of(host, args, now_ms()) {
        Ok(change) => change,
        Err(why) => {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_request", why, false);
        }
    };
    // Checked and applied under the settings write, so a change made in Settings at the same moment
    // is built on, never overwritten.
    let mut why_not = None;
    let saved = host
        .settings_store()
        .update(|s| match apply(&s.proactive_bot, &change) {
            Ok(next) => s.proactive_bot = next,
            Err(why) => why_not = Some(why),
        });
    let saved = match (saved, why_not) {
        (Ok(saved), None) => saved.proactive_bot,
        (_, Some(why)) => {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_request", why, false);
        }
        (Err(why), None) => {
            return SurfaceResult::err(ErrorCode::Unavailable, "not_saved", why, true);
        }
    };
    // This machine follows the change now, also while a Hub move holds other writes back. The Hub's
    // copy learns of it next, or a later move could undo a stop.
    host.bot_services().proactive.note_copied(&saved);
    let hub_copied = !crate::bot::pool::automatic(host)
        || match host.bot_runtime().begin_bot_write(host).await {
            Ok(write) => write.seal(host).await.is_ok(),
            Err(_) => false,
        };
    let store = host.bot_services().proactive.opened();
    if let Some(store) = &store {
        publish_status_change(host, store);
    }
    SurfaceResult::ok(answer(host, &saved, hub_copied))
}

/// The whole state after the change, so the bot confirms what is true now.
fn answer(host: &Host, saved: &ProactiveBotSettings, hub_copied: bool) -> serde_json::Value {
    let now = now_ms();
    let timezone = saved.timezone.as_deref();
    let (morning, during_the_day) = sends(saved);
    let next_briefing = main_bot(host)
        .filter(|_| morning)
        .and_then(|bot| {
            let id = bot.bot_id.as_str();
            // A time that has already passed today starts with the next day.
            next_morning_briefing_slot(saved, id, now, |_| false)
                .filter(|slot| !slot.late_catch_up)
                .or_else(|| {
                    let today = next_morning_briefing_slot(saved, id, now, |_| false)?.firing_id;
                    next_morning_briefing_slot(saved, id, now, |fired| fired == today)
                })
        })
        .and_then(|slot| local_time(slot.due_at_ms, timezone));
    let mut value = json!({
        "saved": true,
        "enabled": saved.enabled,
        "level": saved.proactivity_level,
        "paused": saved.is_paused_at(now),
        "pausedUntil": saved.paused_until_ms.filter(|t| *t > now).and_then(|t| local_time(t, timezone)),
        "morningBriefings": morning,
        "morningTime": saved.morning_briefing_time,
        "morningWeekdays": saved.morning_briefing_weekdays,
        "nextMorningBriefing": next_briefing,
        "messagesDuringTheDay": during_the_day,
        "threads": saved.sources.threads_enabled,
        "github": saved.sources.github_enabled,
        "mutedRepos": saved.muted_repos,
        "mutedProjects": saved.muted_projects,
        "next": "Confirm in one short, natural line what is true now. If it is still off or paused although the person expects messages, say so and offer to turn it on.",
    });
    if !hub_copied {
        value["warning"] = json!(
            "Saved on this machine, but the Hub copy was not updated. If the bot moves to another machine, check there again."
        );
    }
    value
}

#[cfg(test)]
#[path = "chat_tool_tests.rs"]
mod tests;
