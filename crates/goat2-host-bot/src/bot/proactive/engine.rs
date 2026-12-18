//! Proactive Briefing & Event-Driven Contextual Nudge Engine.
//!
//! Coordinates:
//! - 3-source incremental harvesting (Threads, GitHub, opted-in Slack/Discord passive sweep)
//! - Structured-metadata `MemoryService` CAS updates to `projects/<slug>.md`
//! - Pre-emit fence-bound Pool claims (30-day retention) & immediate `output_still_valid` checks
//! - Quiet-hours folding (`is_muted_by_quiet_hours` -> `deferred` into next Morning Briefing)
//! - Silent-when-unchanged (`NothingToDo` = 0 tokens, 0 bubbles, 0 push notifications)
//! - 0-Hz idle / sleep-guarded armed scheduler + 15-second `cards_tx` event coalescer.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{
    BotId, ProactiveAuditOutcome, ProactiveBotSettings, ProactiveBriefing, ProactiveBriefingItem,
    ProactiveBriefingKind, ProactiveBriefingStatus, ProactiveDraft, ProactiveLevel,
    ProactiveProvenance, ProactiveSourceKind, ProactiveStatusSnapshot, ProactiveTriggerKind,
    ProactiveUrgencyTier, ThreadId,
};
use goat2_host_core::core::Host;

use crate::api::CardUpdate;

use super::checkpoint::{ClaimDecision, claim_before_emit, verify_fence_now};
use super::drafts::{is_discord_token_configured, reconcile_slack_draft};
use super::harvester::{harvest_all_sources, snapshot_recent_open_threads};
use super::memory_sync::sync_project_memory_cas;
use super::scheduler::{
    is_quiet_hours_now, local_day_key, missed_today_beyond_grace_firing_id,
    next_morning_briefing_slot, resolve_timezone,
};
use super::store::{DedupStatus, ProactiveStore};
use crate::bot::HostBots;

pub(super) const MAX_ITEMS_PER_BRIEFING: usize = 12;
const EVENT_COALESCE_WINDOW: Duration = Duration::from_secs(15);
const ARMED_SLEEP_GUARD: Duration = Duration::from_secs(30);

/// Bounded exponential retry backoff (`30s -> 60s -> 120s -> 240s` max) for non-terminal
/// scheduled cycle failures (`PoolNotPrimary` or transient storage/replication errors).
pub(crate) fn scheduled_retry_backoff(attempt: u32) -> Duration {
    Duration::from_secs(30u64.saturating_mul(1u64 << attempt.min(3)).min(240))
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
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
        let _ = host.cards_tx().send(CardUpdate::ProactiveChanged {
            status: Arc::new(snapshot),
        });
    }
}

/// Runs one serialized harvest + briefing/nudge evaluation cycle at the current wall-clock time.
pub async fn run_proactive_cycle(
    host: &Host,
    store: &ProactiveStore,
    kind: ProactiveBriefingKind,
    trigger: ProactiveTriggerKind,
    firing_id: String,
    late_catch_up: bool,
    force_include_recent: bool,
) -> Result<(ProactiveAuditOutcome, Option<ProactiveBriefing>, String), String> {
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

/// Runs one serialized harvest + briefing/nudge evaluation cycle at an explicit timestamp `now`.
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
) -> Result<(ProactiveAuditOutcome, Option<ProactiveBriefing>, String), String> {
    let _guard = host.bot_services().proactive.run_lock.lock().await;
    let _ticket = goat2_host_core::bot::runtime::BotWrite::admit(host)?;
    let host_settings = host.settings_store().get();
    let settings = &host_settings.proactive_bot;
    let (id, bot_thread) = authorize_main(host).await?;
    let bot_id = id.as_str();
    if crate::bot::pool::automatic(host)
        && !firing_id.split_once(':').is_some_and(|(_, tail)| {
            tail.strip_prefix(bot_id)
                .is_some_and(|rest| rest.starts_with(':'))
        })
    {
        return Err("proactive firing belongs to a previous Hub main".into());
    }

    if trigger != ProactiveTriggerKind::Manual {
        if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off {
            let _ = store.record_audit(
                bot_id,
                kind,
                trigger,
                ProactiveAuditOutcome::Paused,
                0,
                &[],
                "Proactive bot is disabled.",
                now,
            );
            return Ok((
                ProactiveAuditOutcome::Paused,
                None,
                "Proactive bot is disabled.".into(),
            ));
        }
        if settings.is_paused_at(now) {
            let _ = store.record_audit(
                bot_id,
                kind,
                trigger,
                ProactiveAuditOutcome::Paused,
                0,
                &[],
                "Proactive bot is paused.",
                now,
            );
            return Ok((
                ProactiveAuditOutcome::Paused,
                None,
                "Proactive bot is paused.".into(),
            ));
        }
        if kind == ProactiveBriefingKind::ContextualNudge
            && (!settings.contextual_nudges_enabled
                || settings.proactivity_level == ProactiveLevel::BriefingsOnly)
        {
            return Ok((
                ProactiveAuditOutcome::NothingToDo,
                None,
                "Contextual nudges are turned off.".into(),
            ));
        }
    }

    // Budget gate.
    let day_key = local_day_key(now, settings.timezone.as_deref());
    let used = store.daily_tokens_used(&day_key)?;
    if used >= settings.daily_token_budget {
        if trigger == ProactiveTriggerKind::Schedule {
            store.record_completed_firing(&firing_id, ProactiveAuditOutcome::BudgetPaused, now)?;
        }
        let _ = store.record_audit(
            bot_id,
            kind,
            trigger,
            ProactiveAuditOutcome::BudgetPaused,
            0,
            &[],
            "Daily proactive budget reached; pausing until tomorrow.",
            now,
        );
        return Ok((
            ProactiveAuditOutcome::BudgetPaused,
            None,
            "Daily proactive token budget reached.".into(),
        ));
    }

    // Wake any snoozed items whose snooze deadline has passed (resurfaces once).
    store.wake_expired_snoozes(now)?;

    // Harvest incremental deltas from enabled sources (watermarks deferred in `batch.pending_watermarks`).
    let batch = harvest_all_sources(host, store, settings, now).await;

    // Sync owner-trusted structured metadata into `projects/<slug>.md` via `MemoryService` CAS.
    // Passive Slack/Discord text is structurally excluded by type!
    for (slug, records) in &batch.project_memory_updates {
        if verify_fence_now(host, bot_thread.as_ref()).is_err() {
            break;
        }
        let _ = sync_project_memory_cas(host, slug, records).await;
    }

    let quiet_now = is_quiet_hours_now(&host_settings.notifications, now);
    let initial_status = if quiet_now && kind == ProactiveBriefingKind::ContextualNudge {
        DedupStatus::Deferred
    } else {
        DedupStatus::Active
    };

    // Atomically commit harvested candidates, their associated private channel drafts (so
    // quiet-hours-deferred or capped items never lose their drafts), and source watermarks in
    // one SQLite transaction. Any write failure rolls back all watermarks cleanly.
    if crate::bot::pool::automatic(host) {
        verify_fence_now(host, bot_thread.as_ref())?;
    }
    store.commit_harvest_batch_atomic(
        &batch.items,
        &batch.drafts,
        &batch.pending_watermarks,
        initial_status,
        now,
    )?;

    if quiet_now && kind == ProactiveBriefingKind::ContextualNudge {
        if trigger == ProactiveTriggerKind::Schedule {
            store.record_completed_firing(
                &firing_id,
                ProactiveAuditOutcome::DeferredQuietHours,
                now,
            )?;
        }
        let _ = store.record_audit(
            bot_id,
            kind,
            trigger,
            ProactiveAuditOutcome::DeferredQuietHours,
            0,
            &batch.sources_scanned,
            "Quiet hours active; deferred activity to next Morning Briefing.",
            now,
        );
        return Ok((
            ProactiveAuditOutcome::DeferredQuietHours,
            None,
            "Deferred during quiet hours.".into(),
        ));
    }

    let include_deferred = kind == ProactiveBriefingKind::MorningBriefing;
    let mut candidates: Vec<ProactiveBriefingItem> = store
        .list_pending_candidates(include_deferred, MAX_ITEMS_PER_BRIEFING * 2)?
        .into_iter()
        .map(|row| row.item)
        .filter(|item| !is_item_muted(settings, item))
        .collect();

    // Contextual nudges require Nudge/Interrupt urgency and respect per-source cooldowns.
    if kind == ProactiveBriefingKind::ContextualNudge {
        let cooldown_ms = i64::from(settings.nudge_cooldown_minutes) * 60 * 1000;
        candidates.retain(|item| {
            let urgent_ok = item.urgency >= ProactiveUrgencyTier::Nudge;
            let cooled = !store
                .source_in_cooldown(&item.mute_source_id, cooldown_ms, now)
                .unwrap_or(false);
            urgent_ok && cooled
        });
    }

    // Optional manual preview fallback when the user explicitly requests current open items.
    if candidates.is_empty() && trigger == ProactiveTriggerKind::Manual && force_include_recent {
        candidates = snapshot_recent_open_threads(host, settings);
    }

    // Silent-when-unchanged invariant: 0 tokens, 0 bubbles, 0 push notifications!
    if candidates.is_empty() {
        if trigger == ProactiveTriggerKind::Schedule {
            store.record_completed_firing(&firing_id, ProactiveAuditOutcome::NothingToDo, now)?;
        }
        let _ = store.record_audit(
            bot_id,
            kind,
            trigger,
            ProactiveAuditOutcome::NothingToDo,
            0,
            &batch.sources_scanned,
            "No new actionable activity since last check (0 tokens).",
            now,
        );
        publish_status_change(host, store);
        return Ok((
            ProactiveAuditOutcome::NothingToDo,
            None,
            "No new activity since last check.".into(),
        ));
    }

    // Sort highest urgency first, then newest first, and cap to MAX_ITEMS_PER_BRIEFING.
    candidates.sort_by(|a, b| {
        b.urgency
            .cmp(&a.urgency)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
    });
    candidates.truncate(MAX_ITEMS_PER_BRIEFING);

    let cause_keys: Vec<String> = candidates.iter().map(|i| i.cause_key.clone()).collect();

    // Pre-emit fence-bound Pool claim (PRD §3.6 — at-most-once across failover).
    let claimed_causes = match claim_before_emit(
        host,
        bot_thread.as_ref(),
        bot_id,
        &firing_id,
        &cause_keys,
        now,
    )
    .await?
    {
        ClaimDecision::Claimed(fresh) => fresh,
        ClaimDecision::AlreadyClaimed => {
            if trigger == ProactiveTriggerKind::Schedule {
                store.record_completed_firing(
                    &firing_id,
                    ProactiveAuditOutcome::NothingToDo,
                    now,
                )?;
            }
            let _ = store.record_audit(
                bot_id,
                kind,
                trigger,
                ProactiveAuditOutcome::NothingToDo,
                0,
                &batch.sources_scanned,
                "Already claimed by Pool firing/cause ledger.",
                now,
            );
            return Ok((
                ProactiveAuditOutcome::NothingToDo,
                None,
                "Already surfaced for this firing.".into(),
            ));
        }
        ClaimDecision::PoolNotPrimary(why) => {
            let _ = store.record_audit(
                bot_id,
                kind,
                trigger,
                ProactiveAuditOutcome::PoolNotPrimary,
                0,
                &batch.sources_scanned,
                &format!("Skipped: Pool brain not primary ({why})."),
                now,
            );
            return Ok((
                ProactiveAuditOutcome::PoolNotPrimary,
                None,
                "Skipped because another Pool machine is primary.".into(),
            ));
        }
    };

    let claimed_set: HashSet<&str> = claimed_causes.iter().map(String::as_str).collect();
    candidates.retain(|item| claimed_set.contains(item.cause_key.as_str()));
    if candidates.is_empty() {
        if trigger == ProactiveTriggerKind::Schedule {
            store.record_completed_firing(&firing_id, ProactiveAuditOutcome::NothingToDo, now)?;
        }
        return Ok((
            ProactiveAuditOutcome::NothingToDo,
            None,
            "All candidate items were already surfaced.".into(),
        ));
    }

    let briefing_id = format!("brf_{}", uuid::Uuid::new_v4().simple());
    // Drafts for harvested candidates were already durably committed in `proactive_drafts` inside
    // `commit_harvest_batch_atomic`; `insert_briefing_atomic` attaches `briefing_id` to every
    // surfaced item's pre-persisted `draft_id` atomically.
    let attached_drafts: Vec<ProactiveDraft> = Vec::new();

    let (_, tz_label) = resolve_timezone(settings.timezone.as_deref());
    let title = match kind {
        ProactiveBriefingKind::MorningBriefing => format!(
            "Morning Briefing ({} item{})",
            candidates.len(),
            if candidates.len() == 1 { "" } else { "s" }
        ),
        ProactiveBriefingKind::ContextualNudge => format!(
            "Needs Attention ({} item{})",
            candidates.len(),
            if candidates.len() == 1 { "" } else { "s" }
        ),
    };
    let summary = build_concise_summary(&candidates);
    let briefing = ProactiveBriefing {
        id: briefing_id,
        bot_id: bot_id.to_owned(),
        kind,
        trigger_kind: trigger,
        firing_id: firing_id.clone(),
        created_at_ms: now,
        title,
        summary,
        items: candidates.clone(),
        provenance: ProactiveProvenance {
            trigger_kind: trigger,
            firing_id,
            evaluated_at_ms: now,
            timezone: tz_label,
            sources_scanned: batch.sources_scanned.clone(),
            incomplete_sources: batch.incomplete_sources,
            token_cost_est: batch.token_cost_est,
            late_catch_up,
        },
        status: ProactiveBriefingStatus::Unread,
        token_cost_est: batch.token_cost_est,
    };

    // Final fence verification right before durable insert & broadcast.
    verify_fence_now(host, bot_thread.as_ref())?;
    let inserted = store.insert_briefing_atomic(&briefing, &attached_drafts, now)?;
    if !inserted {
        return Ok((
            ProactiveAuditOutcome::NothingToDo,
            None,
            "Briefing already recorded for this firing.".into(),
        ));
    }

    if kind == ProactiveBriefingKind::ContextualNudge {
        for item in &candidates {
            let _ = store.note_source_nudged(&item.mute_source_id, now);
        }
    }
    let _ = store.add_daily_tokens(&day_key, batch.token_cost_est);
    let _ = store.record_audit(
        bot_id,
        kind,
        trigger,
        ProactiveAuditOutcome::Surfaced,
        batch.token_cost_est,
        &batch.sources_scanned,
        &format!("Surfaced {} item(s).", candidates.len()),
        now,
    );

    publish_status_change(host, store);
    Ok((
        ProactiveAuditOutcome::Surfaced,
        Some(briefing),
        format!("Surfaced {} item(s).", candidates.len()),
    ))
}

fn is_item_muted(settings: &ProactiveBotSettings, item: &ProactiveBriefingItem) -> bool {
    match item.source_kind {
        ProactiveSourceKind::Threads => settings
            .muted_projects
            .iter()
            .any(|m| m == &item.mute_source_id),
        ProactiveSourceKind::Github => settings
            .muted_repos
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&item.mute_source_id)),
        ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => settings
            .muted_channels
            .iter()
            .any(|m| m == &item.mute_source_id),
    }
}

fn build_concise_summary(items: &[ProactiveBriefingItem]) -> String {
    let mut threads = 0usize;
    let mut github = 0usize;
    let mut channels = 0usize;
    for item in items {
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
    parts.join(" · ")
}

mod actions;
pub use actions::handle_action;

/// Background proactive coordinator loop:
/// - Reconciles in-flight drafts on startup.
/// - Parks at **0 Hz** when disabled or paused indefinitely (only wakes on settings change or shutdown).
/// - When armed, sleeps up to `min(delta, 30s)` (0 DB/network/token work until due) and coalesces
///   `cards_tx` thread events over a 15-second window for contextual nudges.
pub async fn run_background_loop(host: Host) {
    run_background_loop_with_clock(host, now_ms).await;
}

pub(super) async fn run_background_loop_with_clock(host: Host, now_ms: impl Fn() -> i64 + Copy) {
    let Ok(store) = ProactiveStore::open(&host.options().data_dir) else {
        return;
    };
    {
        let upkeep = store.clone();
        match tokio::task::spawn_blocking(move || upkeep.maintain_storage()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "proactive store upkeep deferred"),
            Err(error) => tracing::debug!(%error, "proactive store upkeep did not run"),
        }
    }
    let mut recovery_pending = true;
    let wake = host.bot_services().proactive.wake.clone();
    let shutdown = host.bot_services().proactive.shutdown.clone();
    let mut settings_rx = host.settings_store().watch();
    let mut cards_rx = host.subscribe_card_updates();
    let mut pending_nudge_at: Option<tokio::time::Instant> = None;
    let mut unanswered = super::unanswered::Deadlines::default();
    let mut rebuild_deadlines = true;
    let mut missed_logged: HashSet<String> = HashSet::new();
    // Bounded exponential retry backoff for non-terminal scheduled failures (`PoolNotPrimary`,
    // transient storage/replication errors) so a due slot never spins in a tight loop.
    let mut slot_backoff: Option<(String, tokio::time::Instant, u32)> = None;

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        // Recover only on a machine allowed to update draft delivery receipts. A newly
        // acquired lease wakes this loop even if the schedule is disabled.
        if recovery_pending
            && authorize_main(&host).await.is_ok()
            && let Ok(_ticket) = goat2_host_core::bot::runtime::BotWrite::admit(&host)
            && let Ok(slack_inflight) = store.recover_inflight_drafts_on_startup()
        {
            for rec in slack_inflight {
                let _ = reconcile_slack_draft(&host, &store, &rec.draft.id);
            }
            recovery_pending = false;
        }
        // Only changed() marks a version seen. A card winning select at the same
        // time as an unmute must not consume the settings wake and lose the rebuild.
        let settings = settings_rx.borrow().proactive_bot.clone();
        let now = now_ms();

        // 0-Hz park when disabled or indefinitely paused.
        if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off || settings.paused
        {
            pending_nudge_at = None;
            rebuild_deadlines = true;
            slot_backoff = None;
            tokio::select! {
                _ = wake.notified() => {}
                res = settings_rx.changed() => {
                    if res.is_err() { break; }
                    publish_status_change(&host, &store);
                }
            }
            continue;
        }

        let Ok((id, _)) = main_target(&host) else {
            pending_nudge_at = None;
            rebuild_deadlines = true;
            slot_backoff = None;
            tokio::select! {
                _ = wake.notified() => {}
                _ = tokio::time::sleep(ARMED_SLEEP_GUARD) => {}
                res = settings_rx.changed() => if res.is_err() { break; }
            }
            continue;
        };
        let bot_id = id.as_str();
        // Rebuild once on activation, resume, settings changes and missed card events.
        // While armed, only changed threads and due pages require a fold read.
        let next_request = if super::unanswered::enabled(&settings, now) {
            if rebuild_deadlines {
                unanswered.reset(&host, now);
                rebuild_deadlines = false;
            }
            unanswered.tick(&host, &store, now_ms).await
        } else {
            rebuild_deadlines = true;
            None
        };

        // Check if today's slot was missed beyond half-period grace and log once quietly.
        if let Some(missed_fid) =
            missed_today_beyond_grace_firing_id(&settings, bot_id, now, |fid| {
                store.has_firing_id(fid).unwrap_or(false)
            })
            && !missed_logged.contains(&missed_fid)
            && authorize_main(&host)
                .await
                .is_ok_and(|(current, _)| current == id)
            && missed_logged.insert(missed_fid.clone())
        {
            let _ = store.record_completed_firing(
                &missed_fid,
                ProactiveAuditOutcome::MissedBeyondGrace,
                now,
            );
            let _ = store.record_audit(
                bot_id,
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Schedule,
                ProactiveAuditOutcome::MissedBeyondGrace,
                0,
                &[],
                "Missed scheduled Morning Briefing beyond 2h catch-up grace; skipped without burst.",
                now,
            );
        }

        let slot = if !settings.is_paused_at(now) {
            next_morning_briefing_slot(&settings, bot_id, now, |fid| {
                store.has_firing_id(fid).unwrap_or(false)
            })
        } else {
            None
        };

        let now_instant = tokio::time::Instant::now();
        let active_backoff_remaining = slot_backoff.as_ref().and_then(|(fid, until, _)| {
            if slot.as_ref().is_some_and(|s| s.firing_id == *fid) && *until > now_instant {
                Some(*until - now_instant)
            } else {
                None
            }
        });

        if let Some(ref s) = slot
            && s.due_at_ms <= now
            && active_backoff_remaining.is_none()
        {
            let res = run_proactive_cycle(
                &host,
                &store,
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Schedule,
                s.firing_id.clone(),
                s.late_catch_up,
                false,
            )
            .await;
            let retryable_failure = matches!(
                res,
                Err(_) | Ok((ProactiveAuditOutcome::PoolNotPrimary, _, _))
            );
            if retryable_failure {
                let prev_attempts = slot_backoff
                    .as_ref()
                    .filter(|(fid, _, _)| fid == &s.firing_id)
                    .map(|(_, _, n)| *n)
                    .unwrap_or(0);
                let next_attempts = prev_attempts.saturating_add(1);
                let delay = scheduled_retry_backoff(prev_attempts);
                slot_backoff = Some((
                    s.firing_id.clone(),
                    tokio::time::Instant::now() + delay,
                    next_attempts,
                ));
            } else {
                slot_backoff = None;
                continue;
            }
        }

        // Compute bounded sleep duration (30s guard survives macOS sleep drift; 0 work on wakeup).
        // When no morning briefing, temporary pause deadline, or pending nudge is armed, park at
        // true 0-Hz until a settings update, wake signal, or thread card event arrives.
        let pause_remaining_ms = settings
            .paused_until_ms
            .filter(|&until| until > now)
            .map(|until| (until - now).max(100) as u64);
        let backoff_ms = slot_backoff.as_ref().and_then(|(fid, until, _)| {
            if slot.as_ref().is_some_and(|s| s.firing_id == *fid) {
                let rem = until.saturating_duration_since(tokio::time::Instant::now());
                Some(rem.as_millis().max(100) as u64)
            } else {
                None
            }
        });
        let next_schedule_ms = backoff_ms
            .or_else(|| slot.as_ref().map(|s| (s.due_at_ms - now).max(100) as u64))
            .or(pause_remaining_ms)
            .into_iter()
            .chain(next_request.map(|at| at.saturating_sub(now_ms()).max(100) as u64))
            .min();
        let sleep_dur = match (
            next_schedule_ms,
            pending_nudge_at.map(|t| t.saturating_duration_since(tokio::time::Instant::now())),
        ) {
            (Some(ms), Some(nudge_d)) => Some(
                Duration::from_millis(ms)
                    .min(nudge_d)
                    .min(ARMED_SLEEP_GUARD),
            ),
            (Some(ms), None) => Some(Duration::from_millis(ms).min(ARMED_SLEEP_GUARD)),
            (None, Some(nudge_d)) => Some(nudge_d.min(ARMED_SLEEP_GUARD)),
            (None, None) => None,
        };

        tokio::select! {
            _ = wake.notified() => { rebuild_deadlines = true; }
            res = settings_rx.changed() => {
                if res.is_err() { break; }
                rebuild_deadlines = true;
                publish_status_change(&host, &store);
            }
            card_evt = cards_rx.recv() => {
                if !rebuild_deadlines {
                    match &card_evt {
                        Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card)) => {
                            unanswered.changed(card, now_ms());
                        }
                        Ok(CardUpdate::Removed {thread_id, ..}) => unanswered.remove(thread_id),
                        Ok(CardUpdate::Reset(_)) | Err(_) => rebuild_deadlines = true,
                        _ => {}
                    }
                }
                if let Ok(CardUpdate::Changed(card)) = card_evt
                    && settings.contextual_nudges_enabled
                    && settings.proactivity_level != ProactiveLevel::BriefingsOnly
                    && card.kind != goat2_contracts::ThreadKind::Bot
                    && (card.needs_you.is_some()
                        || card.status == goat2_contracts::ThreadStatus::Failed)
                    && pending_nudge_at.is_none()
                {
                    pending_nudge_at = Some(tokio::time::Instant::now() + EVENT_COALESCE_WINDOW);
                }
            }
            _ = async {
                match sleep_dur {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                if let Some(due) = pending_nudge_at
                    && tokio::time::Instant::now() >= due
                {
                    pending_nudge_at = None;
                    let firing_id = format!("event:{bot_id}:{}", now_ms());
                    let _ = run_proactive_cycle(
                        &host,
                        &store,
                        ProactiveBriefingKind::ContextualNudge,
                        ProactiveTriggerKind::Event,
                        firing_id,
                        false,
                        false,
                    )
                    .await;
                }
            }
        }
    }
}
