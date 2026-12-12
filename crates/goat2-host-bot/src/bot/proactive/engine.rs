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
    BotId, CommandValue, ProactiveAction, ProactiveActionResult, ProactiveAuditOutcome,
    ProactiveBotSettings, ProactiveBriefing, ProactiveBriefingItem, ProactiveBriefingKind,
    ProactiveBriefingStatus, ProactiveDraft, ProactiveLevel, ProactiveProvenance,
    ProactiveSourceKind, ProactiveStatusSnapshot, ProactiveTriggerKind, ProactiveUrgencyTier,
    ThreadId,
};
use goat2_host_core::core::Host;

use crate::api::{CardUpdate, CommandReply, Reason, command_error};

use super::checkpoint::{ClaimDecision, claim_before_emit, unclaim_cause, verify_fence_now};
use super::drafts::{
    is_discord_token_configured, prepare_draft_send, reconcile_slack_draft, send_confirmed_draft,
    update_discord_passive_token,
};
use super::harvester::{harvest_all_sources, snapshot_recent_open_threads};
use super::memory_sync::sync_project_memory_cas;
use super::scheduler::{
    is_quiet_hours_now, local_day_key, missed_today_beyond_grace_firing_id,
    next_morning_briefing_slot, resolve_timezone,
};
use super::store::{DedupStatus, ProactiveStore, source_kind_str};
use crate::bot::HostBots;

const MAIN_BOT_ID: &str = "goat";
const MAX_ITEMS_PER_BRIEFING: usize = 12;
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

fn main_bot_thread_id(host: &Host) -> Option<ThreadId> {
    host.bot(&BotId::from(MAIN_BOT_ID))
        .map(|b| b.session_thread_id)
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
    let next_briefing_at_ms = next_morning_briefing_slot(&settings, MAIN_BOT_ID, now, |fid| {
        store.has_firing_id(fid).unwrap_or(false)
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
    let host_settings = host.settings_store().get();
    let settings = &host_settings.proactive_bot;
    let bot_thread = main_bot_thread_id(host);

    if trigger != ProactiveTriggerKind::Manual {
        if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off {
            let _ = store.record_audit(
                MAIN_BOT_ID,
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
                MAIN_BOT_ID,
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
            MAIN_BOT_ID,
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
            MAIN_BOT_ID,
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
            MAIN_BOT_ID,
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
        MAIN_BOT_ID,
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
                MAIN_BOT_ID,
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
                MAIN_BOT_ID,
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
        bot_id: MAIN_BOT_ID.to_owned(),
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
        MAIN_BOT_ID,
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

/// Handles all authenticated owner `ClientFrame::ProactiveAction` requests.
pub async fn handle_action(host: &Host, action: ProactiveAction) -> CommandReply {
    let store = ProactiveStore::open(&host.options().data_dir)
        .map_err(|e| command_error(Reason::Internal, e))?;
    let now = now_ms();

    match action {
        ProactiveAction::GetStatus => {
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::ListBriefings { limit } => {
            let lim = limit.unwrap_or(20);
            let briefings = store
                .list_briefings(lim)
                .map_err(|e| command_error(Reason::Internal, e))?;
            let drafts = store
                .list_drafts(lim)
                .map_err(|e| command_error(Reason::Internal, e))?;
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    briefings: Some(briefings),
                    drafts: Some(drafts),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::RunNow {
            force_include_recent,
        } => {
            let firing_id = format!("manual:{MAIN_BOT_ID}:{}", uuid::Uuid::new_v4().simple());
            let (outcome, briefing, message) = run_proactive_cycle(
                host,
                &store,
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Manual,
                firing_id,
                false,
                force_include_recent.unwrap_or(false),
            )
            .await
            .map_err(|e| command_error(Reason::Internal, e))?;
            let status = build_status_snapshot(host, &store, now_ms())
                .map_err(|e| command_error(Reason::Internal, e))?;
            let briefings = briefing.map(|b| vec![b]);
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    briefings,
                    run_outcome: Some(outcome),
                    message: Some(message),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::DismissBriefing { briefing_id } => {
            store
                .update_briefing_status(&briefing_id, ProactiveBriefingStatus::Dismissed)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::MarkBriefingRead { briefing_id } => {
            store
                .update_briefing_status(&briefing_id, ProactiveBriefingStatus::Read)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::SnoozeItem {
            cause_key,
            until_ms,
        } => {
            if until_ms <= now {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "untilMs must be in the future",
                ));
            }
            let snoozed = store
                .snooze_cause(&cause_key, until_ms)
                .map_err(|e| command_error(Reason::Internal, e))?;
            if snoozed {
                let _ = unclaim_cause(&host.options().data_dir, MAIN_BOT_ID, &cause_key, now);
            }
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::MuteSource {
            kind,
            source_id,
            muted,
        } => {
            let trimmed = source_id.trim().to_owned();
            if trimmed.is_empty() {
                return Err(command_error(
                    Reason::InvalidRequest,
                    "sourceId must not be empty",
                ));
            }
            host.settings_store()
                .update(|s| {
                    let target = match kind {
                        ProactiveSourceKind::Threads => &mut s.proactive_bot.muted_projects,
                        ProactiveSourceKind::Github => &mut s.proactive_bot.muted_repos,
                        ProactiveSourceKind::Slack | ProactiveSourceKind::Discord => {
                            &mut s.proactive_bot.muted_channels
                        }
                    };
                    if muted {
                        if !target.iter().any(|x| x == &trimmed) {
                            target.push(trimmed.clone());
                        }
                    } else {
                        target.retain(|x| x != &trimmed);
                    }
                    s.proactive_bot = s.proactive_bot.clone().normalized();
                })
                .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    message: Some(format!(
                        "{} {} ({})",
                        if muted { "Muted" } else { "Unmuted" },
                        trimmed,
                        source_kind_str(kind)
                    )),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::PrepareDraftSend { draft_id } => {
            let settings = host.settings_store().get().proactive_bot;
            let challenge = prepare_draft_send(&store, &settings, &draft_id, now)
                .map_err(|e| command_error(Reason::NotAllowed, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    draft_challenge: Some(challenge),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::SendDraft {
            draft_id,
            approval_nonce,
            expected_channel_id,
            expected_thread_ts,
            text,
            approved_text_sha256,
        } => {
            let bot_thread = main_bot_thread_id(host);
            let draft = send_confirmed_draft(
                host,
                &store,
                bot_thread.as_ref(),
                &draft_id,
                &approval_nonce,
                &expected_channel_id,
                expected_thread_ts.as_deref(),
                &text,
                &approved_text_sha256,
                now,
            )
            .await
            .map_err(|e| command_error(Reason::NotAllowed, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now_ms())
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    draft: Some(draft),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::DiscardDraft { draft_id } => {
            store
                .discard_draft(&draft_id)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::UpdateDiscordToken { token } => {
            let configured = update_discord_passive_token(host, token)
                .map_err(|e| command_error(Reason::Internal, e))?;
            publish_status_change(host, &store);
            let status = build_status_snapshot(host, &store, now)
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    status: Some(status),
                    message: Some(if configured {
                        "Discord passive bot token saved.".into()
                    } else {
                        "Discord passive bot token cleared.".into()
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
        ProactiveAction::ListAudit { limit } => {
            let audit = store
                .list_audit(limit.unwrap_or(50))
                .map_err(|e| command_error(Reason::Internal, e))?;
            Ok(CommandValue {
                proactive: Some(Box::new(ProactiveActionResult {
                    audit: Some(audit),
                    ..Default::default()
                })),
                ..Default::default()
            })
        }
    }
}

/// Background proactive coordinator loop:
/// - Reconciles in-flight drafts on startup.
/// - Parks at **0 Hz** when disabled or paused indefinitely (only wakes on settings change or shutdown).
/// - When armed, sleeps up to `min(delta, 30s)` (0 DB/network/token work until due) and coalesces
///   `cards_tx` thread events over a 15-second window for contextual nudges.
pub async fn run_background_loop(host: Host) {
    let Ok(store) = ProactiveStore::open(&host.options().data_dir) else {
        return;
    };
    // Startup crash recovery for in-flight drafts.
    if let Ok(slack_inflight) = store.recover_inflight_drafts_on_startup() {
        for rec in slack_inflight {
            let _ = reconcile_slack_draft(&host, &store, &rec.draft.id);
        }
    }

    let wake = host.bot_services().proactive.wake.clone();
    let shutdown = host.bot_services().proactive.shutdown.clone();
    let mut settings_rx = host.settings_store().watch();
    let mut cards_rx = host.subscribe_card_updates();
    let mut pending_nudge_at: Option<tokio::time::Instant> = None;
    let mut missed_logged: HashSet<String> = HashSet::new();
    // Bounded exponential retry backoff for non-terminal scheduled failures (`PoolNotPrimary`,
    // transient storage/replication errors) so a due slot never spins in a tight loop.
    let mut slot_backoff: Option<(String, tokio::time::Instant, u32)> = None;

    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        let settings = settings_rx.borrow_and_update().proactive_bot.clone();
        let now = now_ms();

        // 0-Hz park when disabled or indefinitely paused.
        if !settings.enabled || settings.proactivity_level == ProactiveLevel::Off || settings.paused
        {
            pending_nudge_at = None;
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

        // Check if today's slot was missed beyond half-period grace and log once quietly.
        if let Some(missed_fid) =
            missed_today_beyond_grace_firing_id(&settings, MAIN_BOT_ID, now, |fid| {
                store.has_firing_id(fid).unwrap_or(false)
            })
            && missed_logged.insert(missed_fid.clone())
        {
            let _ = store.record_completed_firing(
                &missed_fid,
                ProactiveAuditOutcome::MissedBeyondGrace,
                now,
            );
            let _ = store.record_audit(
                MAIN_BOT_ID,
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
            next_morning_briefing_slot(&settings, MAIN_BOT_ID, now, |fid| {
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
            .or(pause_remaining_ms);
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
            _ = wake.notified() => {}
            res = settings_rx.changed() => {
                if res.is_err() { break; }
                publish_status_change(&host, &store);
            }
            card_evt = cards_rx.recv() => {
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
                    let firing_id = format!("event:{MAIN_BOT_ID}:{}", now_ms());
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
