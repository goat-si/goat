//! Proactive briefings and nudges: shared gates and status here, one cycle in `cycle`, the
//! background loop in `run_loop` and the person's own actions in `actions`.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{
    BotId, ProactiveAuditOutcome, ProactiveBotSettings, ProactiveBriefing, ProactiveBriefingItem,
    ProactiveBriefingKind, ProactiveBriefingStatus, ProactiveLevel, ProactiveProvenance,
    ProactiveSourceKind, ProactiveStatusSnapshot, ProactiveTriggerKind, ProactiveUrgencyTier,
    ThreadId,
};
use goat2_host_core::core::Host;

use crate::api::CardUpdate;

use super::checkpoint::{ClaimDecision, claim_before_emit, verify_fence_now};
use super::drafts::{is_discord_token_configured, reconcile_slack_draft};
use super::harvester::snapshot_recent_open_threads;
use super::memory_sync::sync_project_memory_cas;
use super::scheduler::{
    is_quiet_hours_now, local_day_key, missed_today_beyond_grace_firing_id,
    next_morning_briefing_slot, resolve_timezone,
};
use super::store::{DedupStatus, ProactiveStore};
use crate::bot::HostBots;

pub(super) const MAX_ITEMS_PER_BRIEFING: usize = 12;
const EVENT_COALESCE_WINDOW: Duration = Duration::from_secs(15);

/// Bounded exponential retry backoff (`30s -> 60s -> 120s -> 240s` max) for non-terminal
/// scheduled cycle failures (`PoolNotPrimary` or transient storage/replication errors).
pub(crate) fn scheduled_retry_backoff(attempt: u32) -> Duration {
    Duration::from_secs(30u64.saturating_mul(1u64 << attempt.min(3)).min(240))
}

pub fn now_ms() -> i64 {
    goat2_host_kit::primitives::now_ms_i64()
}

/// Resolve once per operation so the ID used for claims and the thread we fence agree.
pub(super) fn main_target(host: &Host) -> Result<(BotId, Option<ThreadId>), String> {
    if host.bot_runtime().bot_writes_frozen(host) {
        return Err("Hub writes are frozen".into());
    }
    if let Some(main) = crate::bot::pool::mapped_main(host) {
        return Ok((main.bot_id, Some(main.session_thread_id)));
    }
    if crate::bot::pool::automatic(host) {
        return Err("automatic Hub main is not ready on this machine".into());
    }
    Ok((BotId::from("goat"), None))
}

pub(super) async fn authorize_main(host: &Host) -> Result<(BotId, Option<ThreadId>), String> {
    let target = main_target(host)?;
    if crate::bot::pool::automatic(host) {
        let thread = target.1.as_ref().ok_or("no automatic Hub main thread")?;
        crate::bot::pool_brain::output_allowed(host, thread)
            .await
            .map_err(|e| e.to_string())?;
        verify_fence_now(host, Some(thread))?;
    }
    Ok(target)
}

pub fn build_status_snapshot(
    host: &Host,
    store: &ProactiveStore,
    now: i64,
) -> Result<ProactiveStatusSnapshot, String> {
    let settings = host.settings_store().get().proactive_bot;
    let day_key = local_day_key(now, settings.timezone.as_deref());
    let daily_tokens_used = store.daily_tokens_used(&day_key)?;
    let (unread_briefings, pending_drafts, last_run_at_ms, last_outcome) =
        store.counts_summary()?;
    let latest_briefing = store.list_briefings(1)?.into_iter().next();
    let next_briefing_at_ms = main_target(host)
        .ok()
        .and_then(|(id, _)| {
            next_morning_briefing_slot(&settings, id.as_str(), now, |fid| {
                store.has_firing_id(fid).unwrap_or(false)
            })
        })
        .map(|slot| slot.due_at_ms);

    Ok(ProactiveStatusSnapshot {
        enabled: settings.enabled,
        paused: settings.is_paused_at(now),
        paused_until_ms: settings.paused_until_ms,
        next_briefing_at_ms,
        last_run_at_ms,
        last_outcome,
        unread_briefings,
        pending_drafts,
        daily_tokens_used,
        daily_token_budget: settings.daily_token_budget,
        discord_token_configured: is_discord_token_configured(host),
        latest_briefing,
    })
}

pub fn publish_status_change(host: &Host, store: &ProactiveStore) {
    if let Ok(snapshot) = build_status_snapshot(host, store, now_ms()) {
        let status = Arc::new(snapshot);
        host.bot_services().proactive.remember(&status);
        let _ = host
            .cards_tx()
            .send(CardUpdate::ProactiveChanged { status });
    }
}

/// One cycle at the wall clock, harvesting every enabled source.
pub async fn run_proactive_cycle(
    host: &Host,
    store: &ProactiveStore,
    kind: ProactiveBriefingKind,
    trigger: ProactiveTriggerKind,
    firing_id: String,
    late_catch_up: bool,
    force_include_recent: bool,
) -> Result<cycle::CycleResult, String> {
    run_proactive_cycle_at(
        host,
        store,
        kind,
        trigger,
        firing_id,
        late_catch_up,
        force_include_recent,
        now_ms(),
    )
    .await
}

/// [run_proactive_cycle] at an explicit time.
// discipline-allow: suppression-reason explicit clock and trigger arguments keep cycle execution deterministic in tests
#[allow(clippy::too_many_arguments)]
pub async fn run_proactive_cycle_at(
    host: &Host,
    store: &ProactiveStore,
    kind: ProactiveBriefingKind,
    trigger: ProactiveTriggerKind,
    firing_id: String,
    late_catch_up: bool,
    force_include_recent: bool,
    now: i64,
) -> Result<cycle::CycleResult, String> {
    let request = cycle::Request {
        kind,
        trigger,
        firing_id,
        scope: super::harvester::HarvestScope::AllEnabled,
        late_catch_up,
        force_include_recent,
        card_only: false,
    };
    cycle::run(host, store, request, now).await
}

fn is_item_muted(
    settings: &ProactiveBotSettings,
    item: &ProactiveBriefingItem,
    now_ms: i64,
) -> bool {
    if super::watches::is_dropped(settings, item, now_ms) {
        return true;
    }
    if is_web_item(item) {
        return false;
    }
    match item.source_kind {
        ProactiveSourceKind::Threads => settings
            .muted_projects
            .iter()
            .any(|m| m == &item.mute_source_id),
        ProactiveSourceKind::Github => settings
            .muted_repos
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&item.mute_source_id)),
        // Also one that was removed, or whose source was turned off, after the item was collected.
        ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => {
            let id = item.mute_source_id.split_once(':').map_or("", |(_, id)| id);
            !settings.reads_channel(item.source_kind, id)
        }
    }
}

fn is_web_item(item: &ProactiveBriefingItem) -> bool {
    (item.watch.as_ref()).is_some_and(|w| w.kind == goat2_contracts::ProactiveWatchKind::Web)
}

fn build_concise_summary(items: &[ProactiveBriefingItem]) -> String {
    let mut threads = 0usize;
    let mut github = 0usize;
    let mut channels = 0usize;
    let mut web = 0usize;
    for item in items {
        if is_web_item(item) {
            web += 1;
            continue;
        }
        match item.source_kind {
            ProactiveSourceKind::Threads => threads += 1,
            ProactiveSourceKind::Github => github += 1,
            ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => channels += 1,
        }
    }
    let mut parts = Vec::new();
    if github > 0 {
        parts.push(format!("{github} GitHub"));
    }
    if threads > 0 {
        parts.push(format!(
            "{threads} thread{}",
            if threads == 1 { "" } else { "s" }
        ));
    }
    if channels > 0 {
        parts.push(format!("{channels} channel"));
    }
    if web > 0 {
        parts.push(format!("{web} web"));
    }
    parts.join(" · ")
}

mod actions;
pub(crate) mod cycle;
mod run_loop;
pub use actions::handle_action;
pub(super) use run_loop::main_busy;
pub use run_loop::run_background_loop;
#[cfg(test)]
pub(super) use run_loop::{run_background_loop_with_clock, sweep_every_ms};
