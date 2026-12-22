//! `bot.proactive_quiet`: the person tells the main bot to stop, pause or mute what it sends on its
//! own, and the host's saved settings change, so nothing depends on the bot remembering a promise.
//!
//! `proactiveBot` is a person's setting. This path is its one other writer, and it only makes
//! things quieter ([super::silence]). It answers only in the main bot's own chat, in a run whose
//! every message the person wrote in a GOAT client. Anything it cannot tell is refused.

use std::collections::BTreeSet;

use goat2_contracts::{BotId, BotProfile, InputId, LogEvent, ProactiveSourceKind, ThreadKind};
use goat2_host_core::core::Host;
use goat2_host_ports::connectors::provenance::is_person_composed_input;
use serde_json::json;

use super::engine::{now_ms, publish_status_change};
use super::silence::{self, MAX_PAUSE_HOURS, Quiet};
use crate::api::{
    BotProactiveQuietArgs, Caller, ErrorCode, ProactiveQuietAction as Action,
    ProactiveQuietSource as Source, SurfaceResult,
};
use crate::bot::HostBots;
use crate::bot::guards::{self, reply_sink};

const INPUT_PAGES: usize = 8;
const PAGE: usize = 500;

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
            "only the main bot, in its own chat with the person, can quiet proactive messages",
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
    source: Source,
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
        Source::Repo => repo_slug(raw)
            .map(|repo| (ProactiveSourceKind::Github, repo))
            .ok_or_else(|| "id must be owner/repo".into()),
        Source::Slack => channel(ProactiveSourceKind::Slack, "slack:"),
        Source::Discord => channel(ProactiveSourceKind::Discord, "discord:"),
        Source::Project => {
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

fn change_of(host: &Host, args: &BotProactiveQuietArgs, now: i64) -> Result<Quiet, String> {
    let no_source = args.source.is_none() && args.id.is_none();
    match args.action {
        Action::Pause => {
            let hours = args
                .hours
                .filter(|h| (1..=MAX_PAUSE_HOURS).contains(h) && no_source)
                .ok_or_else(|| {
                    format!("pause takes hours from 1 to {MAX_PAUSE_HOURS} and nothing else")
                })?;
            Ok(Quiet::PauseUntil(now + i64::from(hours) * 3_600_000))
        }
        Action::Mute => match (args.source, args.id.as_deref(), args.hours) {
            (Some(source), Some(id), None) => {
                source_id(host, source, id).map(|(kind, id)| Quiet::Mute { kind, id })
            }
            _ => Err("mute takes source and id and nothing else".into()),
        },
        _ if args.hours.is_some() || !no_source => {
            Err("this action takes no hours, source or id".into())
        }
        Action::TurnOff => Ok(Quiet::TurnOff),
        Action::BriefingsOnly => Ok(Quiet::BriefingsOnly),
        Action::StopMorningBriefings => Ok(Quiet::StopMorningBriefings),
    }
}

pub async fn proactive_quiet(
    host: &Host,
    caller: &Caller,
    args: BotProactiveQuietArgs,
) -> SurfaceResult {
    if let Err(denied) = may_call(host, caller) {
        return denied;
    }
    let change = match change_of(host, &args, now_ms()) {
        Ok(change) => change,
        Err(why) => {
            return SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_request", why, false);
        }
    };
    // Checked and applied under the settings write, so a person's change made at the same moment
    // is built on, never overwritten.
    let mut why_not = None;
    let saved = host
        .settings_store()
        .update(|s| match silence::apply(&s.proactive_bot, &change) {
            Ok(next) => s.proactive_bot = next,
            Err(why) => why_not = Some(why),
        });
    let saved = match (saved, why_not) {
        (Ok(saved), None) => saved.proactive_bot,
        (_, Some(why)) => {
            return SurfaceResult::err(ErrorCode::FailedPrecondition, "not_saved", why, false);
        }
        (Err(why), None) => {
            return SurfaceResult::err(ErrorCode::Unavailable, "not_saved", why, true);
        }
    };
    // This machine is quiet now, also while a Hub move holds other writes back. The Hub's copy
    // learns of it next, or a later move could undo the stop.
    host.bot_services().proactive.note_copied(&saved);
    let hub_copied = !crate::bot::pool::automatic(host)
        || match host.bot_runtime().begin_bot_write(host).await {
            Ok(write) => write.seal(host).await.is_ok(),
            Err(_) => false,
        };
    if let Some(store) = host.bot_services().proactive.opened() {
        publish_status_change(host, &store);
    }
    let muted = match &change {
        Quiet::Mute { id, .. } => Some(id.clone()),
        _ => None,
    };
    let mut value = json!({
        "saved": true,
        "enabled": saved.enabled,
        "level": saved.proactivity_level,
        "morningBriefings": saved.enabled && saved.morning_briefing_enabled,
        "pausedUntilMs": saved.paused_until_ms,
        "muted": muted,
        "next": "Tell the person in one short line what is now off, and that Settings > Proactive turns it back on. You cannot turn it back on.",
    });
    if !hub_copied {
        value["warning"] = json!(
            "Saved on this machine, but the Hub copy was not updated. If the bot moves to another machine, the person should check Settings there."
        );
    }
    SurfaceResult::ok(value)
}

#[cfg(test)]
#[path = "quiet_tool_tests.rs"]
mod tests;
