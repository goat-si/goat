//! Opt-in read-only stewardship diagnostics (L1-P2-02).
//!
//! Diagnoses repeatedly failing routines, stalled subagents, and idle goals without mutating
//! them or calling an LLM (0 tokens). Surfaces at most 1 deduplicated owner card per cause,
//! holds notifications during night quiet hours, and auto-closes cards upon recovery.

use std::collections::HashSet;

use goat2_contracts::{
    ProactiveAuditOutcome, ProactiveBriefing, ProactiveBriefingItem, ProactiveBriefingKind,
    ProactiveBriefingStatus, ProactiveProvenance, ProactiveSourceKind, ProactiveTriggerKind,
    ProactiveUrgencyTier, ProviderGoalStatus, ProviderWaitState, ThreadKind, ThreadStatus,
};
use goat2_host_core::core::Host;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_host_ports::scheduled_tasks::{LastRunRecord, LastRunStatus, TaskRecord};

use super::engine::{main_target, publish_status_change};
use super::scheduler::is_quiet_hours_now;
use super::store::{
    ProactiveStore, StewardshipCauseKind, StewardshipCauseRow, StewardshipCauseState,
    StewardshipConfig,
};
use crate::bot::{HostBots as _, watchdog, work_ledger};

const RESTART_INTERRUPTED_SNIPPET: &str = "interrupted by host restart";

/// One read-only stewardship finding before deduplication or quiet-hours gating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardshipFinding {
    pub cause_key: String,
    pub cause_kind: StewardshipCauseKind,
    pub entity_id: String,
    pub title: String,
    pub summary: String,
    pub why_surfaced: String,
    pub thread_id: Option<String>,
    pub project_id: Option<String>,
    pub updated_at_ms: i64,
}

/// Summary of one stewardship sweep pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StewardshipSweepReport {
    pub ran: bool,
    pub deferred_quiet_hours: bool,
    pub findings: usize,
    pub cards_opened: usize,
    pub cards_auto_closed: usize,
    pub deferred_cleared: usize,
}

/// Reads the opt-in stewardship configuration from the proactive store (default disabled).
pub fn get_config(host: &Host) -> Result<StewardshipConfig, String> {
    let store = host.bot_services().proactive.store(host)?;
    store.get_stewardship_config()
}

/// Updates the opt-in stewardship configuration and wakes the proactive loop.
pub fn set_config(
    host: &Host,
    cfg: &StewardshipConfig,
    now_ms: i64,
) -> Result<StewardshipConfig, String> {
    let store = host.bot_services().proactive.store(host)?;
    let saved = store.set_stewardship_config(cfg, now_ms)?;
    host.bot_services().proactive.wake.notify_one();
    Ok(saved)
}

/// Lists tracked stewardship cause states (open, deferred, recovered).
pub fn list_causes(host: &Host) -> Result<Vec<StewardshipCauseRow>, String> {
    let store = host.bot_services().proactive.store(host)?;
    store.list_stewardship_causes()
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn is_restart_interrupted(run: &LastRunRecord) -> bool {
    run.error
        .as_deref()
        .is_some_and(|e| e.to_ascii_lowercase().contains(RESTART_INTERRUPTED_SNIPPET))
}

/// Counts consecutive recent completed failures for a scheduled routine.
/// `recent_runs` is stored newest-first (index 0 is newest; see `ScheduleStore::record_dispatch_started`),
/// so we walk forward from index 0, skipping in-flight runs and host-restart interruption rows.
pub fn trailing_routine_failures(task: &TaskRecord) -> u32 {
    let mut consecutive = 0u32;
    let runs: Vec<&LastRunRecord> = if !task.recent_runs.is_empty() {
        task.recent_runs.iter().collect()
    } else {
        task.last_run.iter().collect()
    };
    for run in runs.iter() {
        if run.status.eq_ignore_ascii_case("running") || is_restart_interrupted(run) {
            continue;
        }
        if run.status.eq_ignore_ascii_case("failed") {
            consecutive = consecutive.saturating_add(1);
        } else {
            break;
        }
    }
    if consecutive == 0
        && task.recent_runs.is_empty()
        && task.last_run.is_none()
        && task.last_run_status == LastRunStatus::Failed
    {
        return 1;
    }
    consecutive
}

/// Returns `(findings, probe_complete)`. `probe_complete` is true only when every scheduled-task
/// row decoded cleanly via `list_tasks(None)`; on any corrupt row it falls back to
/// `list_readable_tasks()` with `probe_complete = false` so active cards are never falsely closed.
fn probe_failing_routines(
    host: &Host,
    cfg: &StewardshipConfig,
    muted_projects: &[String],
    now_ms: i64,
) -> Result<(Vec<StewardshipFinding>, bool), String> {
    let (tasks, complete) = {
        let store = host.scheduled_tasks().store();
        let guard = store
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.list_tasks(None) {
            Ok(all) => (all, true),
            Err(strict_err) => {
                tracing::warn!(%strict_err, "strict scheduled task scan failed; falling back to partial readable scan");
                let partial = guard
                    .list_readable_tasks()
                    .map_err(|e| format!("read scheduled tasks failed: {e}"))?;
                (partial, false)
            }
        }
    };
    let mut out = Vec::new();
    for task in tasks {
        if !task.enabled || task.expired_at(now_ms) {
            continue;
        }
        if !task.project_id.is_empty() && muted_projects.iter().any(|m| m == &task.project_id) {
            continue;
        }
        if let Some(tid) = task.bound_thread_id.as_deref()
            && host.keeps_workspace_data(&goat2_contracts::ThreadId::new(tid))
        {
            continue;
        }
        let failures = trailing_routine_failures(&task);
        if failures < cfg.failing_routine_min_consecutive {
            continue;
        }
        let err_snippet = task
            .last_run_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| goat2_contracts::text::clamp_chars(s, 140));
        let summary = match err_snippet {
            Some(err) => format!(
                "Routine \"{}\" failed {failures} consecutive times (last error: {err}).",
                task.title
            ),
            None => format!(
                "Routine \"{}\" failed {failures} consecutive times.",
                task.title
            ),
        };
        out.push(StewardshipFinding {
            cause_key: format!("stewardship:failing_routine:{}", task.id),
            cause_kind: StewardshipCauseKind::FailingRoutine,
            entity_id: task.id.clone(),
            title: format!("Repeatedly failing routine: {}", task.title),
            summary,
            why_surfaced: format!(
                "{failures} consecutive failed runs (threshold: {}).",
                cfg.failing_routine_min_consecutive
            ),
            thread_id: task.bound_thread_id.clone(),
            project_id: (!task.project_id.is_empty()).then(|| task.project_id.clone()),
            updated_at_ms: task.last_run_at_ms.unwrap_or(now_ms),
        });
    }
    Ok((out, complete))
}

fn probe_stalled_subagents(
    host: &Host,
    cfg: &StewardshipConfig,
    muted_projects: &[String],
    now_ms: i64,
) -> Vec<StewardshipFinding> {
    let mut out = Vec::new();
    let mut seen_threads: HashSet<String> = HashSet::new();

    if watchdog::serves_rows(host) {
        let ledger_stalled: Vec<(String, String, i64)> = work_ledger::with(host, |ledger| {
            ledger
                .entries
                .iter()
                .filter(|e| {
                    e.state == work_ledger::WorkState::Running
                        && !e.stall_waited
                        && !e.waiting_usage_limit
                        && e.asks.is_empty()
                        && !e.asks_unread
                        && now_ms.saturating_sub(e.last_progress_at_ms) >= cfg.stalled_subagent_ms
                })
                .filter_map(|e| {
                    let tid = e.thread_id.as_ref()?.as_str().to_owned();
                    let label = if e.task.trim().is_empty() {
                        e.work_key.clone()
                    } else {
                        goat2_contracts::text::clamp_chars(e.task.trim(), 80)
                    };
                    Some((tid, label, e.last_progress_at_ms))
                })
                .collect()
        });
        for (tid_str, title, last_progress_ms) in ledger_stalled {
            let tid = goat2_contracts::ThreadId::new(&tid_str);
            if let Some(card) = host.store().card(&tid) {
                if card.archived_at.is_some() || card.settled_at.is_some() {
                    continue;
                }
                if card
                    .project_id
                    .as_ref()
                    .is_some_and(|p| muted_projects.iter().any(|m| m == p.as_str()))
                {
                    continue;
                }
            }
            if !seen_threads.insert(tid_str.clone()) {
                continue;
            }
            let mins = now_ms.saturating_sub(last_progress_ms) / 60_000;
            out.push(StewardshipFinding {
                cause_key: format!("stewardship:stalled_subagent:{tid_str}"),
                cause_kind: StewardshipCauseKind::StalledSubagent,
                entity_id: tid_str.clone(),
                title: format!("Stalled subagent: {title}"),
                summary: format!("Subagent \"{title}\" has shown no progress for {mins} min."),
                why_surfaced: format!(
                    "Running without progress or open asks for >= {} min.",
                    cfg.stalled_subagent_ms / 60_000
                ),
                thread_id: Some(tid_str),
                project_id: host
                    .store()
                    .card(&tid)
                    .and_then(|c| c.project_id.map(|p| p.to_string())),
                updated_at_ms: last_progress_ms,
            });
        }
    }

    for card in host.store().cards() {
        if card.kind != ThreadKind::Worker
            || card.status != ThreadStatus::Running
            || card.active_run_id.is_none()
            || card.open_asks > 0
            || card.needs_you.is_some()
            || card.archived_at.is_some()
            || card.settled_at.is_some()
            || card.machine.is_some()
            || host.keeps_workspace_data(&card.id)
        {
            continue;
        }
        if card.provider_wait.as_ref().is_some_and(|w| {
            matches!(
                w.state,
                ProviderWaitState::Retrying | ProviderWaitState::Exhausted
            )
        }) {
            continue;
        }
        if card
            .project_id
            .as_ref()
            .is_some_and(|p| muted_projects.iter().any(|m| m == p.as_str()))
        {
            continue;
        }
        let Some(updated_ms) = parse_rfc3339_ms(&card.updated_at) else {
            continue;
        };
        if now_ms.saturating_sub(updated_ms) < cfg.stalled_subagent_ms {
            continue;
        }
        let tid_str = card.id.as_str().to_owned();
        if !seen_threads.insert(tid_str.clone()) {
            continue;
        }
        let mins = now_ms.saturating_sub(updated_ms) / 60_000;
        out.push(StewardshipFinding {
            cause_key: format!("stewardship:stalled_subagent:{tid_str}"),
            cause_kind: StewardshipCauseKind::StalledSubagent,
            entity_id: tid_str.clone(),
            title: format!("Stalled subagent: {}", card.title),
            summary: format!(
                "Subagent \"{}\" has shown no progress for {mins} min.",
                card.title
            ),
            why_surfaced: format!(
                "Running without progress or open asks for >= {} min.",
                cfg.stalled_subagent_ms / 60_000
            ),
            thread_id: Some(tid_str),
            project_id: card.project_id.map(|p| p.to_string()),
            updated_at_ms: updated_ms,
        });
    }
    out
}

fn probe_idle_goals(
    host: &Host,
    cfg: &StewardshipConfig,
    muted_projects: &[String],
    now_ms: i64,
) -> Vec<StewardshipFinding> {
    let mut out = Vec::new();
    for card in host.store().cards() {
        if card.archived_at.is_some()
            || card.settled_at.is_some()
            || card.machine.is_some()
            || card.active_run_id.is_some()
            || card.open_asks > 0
            || host.keeps_workspace_data(&card.id)
        {
            continue;
        }
        let Some(goal) = card.goal.as_ref() else {
            continue;
        };
        if goal.status != ProviderGoalStatus::Active {
            continue;
        }
        if card
            .project_id
            .as_ref()
            .is_some_and(|p| muted_projects.iter().any(|m| m == p.as_str()))
        {
            continue;
        }
        let updated_ms = parse_rfc3339_ms(&card.updated_at);
        let checked_ms = goal.last_check.as_deref().and_then(parse_rfc3339_ms);
        let Some(last_activity_ms) = updated_ms.into_iter().chain(checked_ms).max() else {
            continue;
        };
        if now_ms.saturating_sub(last_activity_ms) < cfg.idle_goal_ms {
            continue;
        }
        let hours = now_ms.saturating_sub(last_activity_ms) / 3_600_000;
        let tid_str = card.id.as_str().to_owned();
        let objective = goat2_contracts::text::clamp_chars(goal.objective.trim(), 120);
        out.push(StewardshipFinding {
            cause_key: format!("stewardship:idle_goal:{tid_str}"),
            cause_kind: StewardshipCauseKind::IdleGoal,
            entity_id: tid_str.clone(),
            title: format!("Idle goal: {}", card.title),
            summary: format!("Goal \"{objective}\" has been idle for {hours}h with no active run."),
            why_surfaced: format!(
                "Active goal idle for >= {} min with no open asks.",
                cfg.idle_goal_ms / 60_000
            ),
            thread_id: Some(tid_str),
            project_id: card.project_id.map(|p| p.to_string()),
            updated_at_ms: last_activity_ms,
        });
    }
    out
}

fn build_owner_card(bot_id: &str, finding: &StewardshipFinding, now_ms: i64) -> ProactiveBriefing {
    let item = ProactiveBriefingItem {
        cause_key: finding.cause_key.clone(),
        source_kind: ProactiveSourceKind::Threads,
        urgency: ProactiveUrgencyTier::Nudge,
        title: finding.title.clone(),
        summary: finding.summary.clone(),
        source_label: match finding.cause_kind {
            StewardshipCauseKind::FailingRoutine => "Routine".into(),
            StewardshipCauseKind::StalledSubagent => "Subagent".into(),
            StewardshipCauseKind::IdleGoal => "Goal".into(),
        },
        mute_source_id: finding
            .project_id
            .clone()
            .unwrap_or_else(|| "stewardship".to_owned()),
        updated_at_ms: finding.updated_at_ms,
        thread_id: finding.thread_id.clone(),
        external_url: None,
        repo: None,
        project_id: finding.project_id.clone(),
        draft_id: None,
        why_surfaced: finding.why_surfaced.clone(),
        watch: None,
    };
    let firing_id = format!("stewardship:{}", finding.cause_key);
    ProactiveBriefing {
        id: format!("stew_{}", uuid::Uuid::new_v4().simple()),
        bot_id: bot_id.to_owned(),
        kind: ProactiveBriefingKind::ContextualNudge,
        trigger_kind: ProactiveTriggerKind::Schedule,
        firing_id: firing_id.clone(),
        created_at_ms: now_ms,
        title: finding.title.clone(),
        summary: finding.summary.clone(),
        items: vec![item],
        provenance: ProactiveProvenance {
            trigger_kind: ProactiveTriggerKind::Schedule,
            firing_id,
            evaluated_at_ms: now_ms,
            timezone: "UTC".into(),
            sources_scanned: vec!["stewardship".into()],
            incomplete_sources: Vec::new(),
            token_cost_est: 0,
            late_catch_up: false,
        },
        status: ProactiveBriefingStatus::Unread,
        token_cost_est: 0,
    }
}

/// Runs one opt-in read-only stewardship sweep at `now_ms`.
pub fn run_stewardship_sweep_at(
    host: &Host,
    store: &ProactiveStore,
    now_ms: i64,
) -> Result<StewardshipSweepReport, String> {
    let cfg = store.get_stewardship_config()?;
    if !cfg.enabled {
        return Ok(StewardshipSweepReport::default());
    }
    let settings = host.settings_store().get();
    if settings.proactive_bot.is_paused_at(now_ms) {
        return Ok(StewardshipSweepReport::default());
    }
    let bot_id = main_target(host)
        .map(|(id, _)| id.as_str().to_owned())
        .unwrap_or_else(|_| "goat".to_owned());
    let muted = &settings.proactive_bot.muted_projects;

    let mut findings = Vec::new();
    let routines_probe_ok = match probe_failing_routines(host, &cfg, muted, now_ms) {
        Ok((mut rows, complete)) => {
            findings.append(&mut rows);
            complete
        }
        Err(err) => {
            tracing::warn!(%err, "stewardship routine probe skipped");
            false
        }
    };
    findings.extend(probe_stalled_subagents(host, &cfg, muted, now_ms));
    findings.extend(probe_idle_goals(host, &cfg, muted, now_ms));

    let active_keys: HashSet<&str> = findings.iter().map(|f| f.cause_key.as_str()).collect();
    let quiet = is_quiet_hours_now(&settings.notifications, now_ms);
    let mut report = StewardshipSweepReport {
        ran: true,
        deferred_quiet_hours: quiet && !findings.is_empty(),
        findings: findings.len(),
        ..Default::default()
    };

    // 1. Auto-close any open or deferred causes whose condition has recovered.
    for row in store.list_stewardship_causes()? {
        if row.state == StewardshipCauseState::Recovered {
            continue;
        }
        if row.cause_kind == StewardshipCauseKind::FailingRoutine && !routines_probe_ok {
            continue;
        }
        if !active_keys.contains(row.cause_key.as_str()) {
            let closed = store.close_recovered_stewardship_cause(&row.cause_key, now_ms)?;
            if closed.is_some() {
                report.cards_auto_closed += 1;
            } else {
                report.deferred_cleared += 1;
            }
        }
    }

    // 2. Surface 1 deduplicated owner card per cause, or hold during night quiet hours.
    if quiet {
        let mut deferred_any = false;
        for f in &findings {
            deferred_any |= store.upsert_stewardship_deferred(
                &f.cause_key,
                f.cause_kind,
                &f.entity_id,
                &f.summary,
                now_ms,
            )?;
        }
        if deferred_any {
            let _ = store.record_audit(
                &bot_id,
                ProactiveBriefingKind::ContextualNudge,
                ProactiveTriggerKind::Schedule,
                ProactiveAuditOutcome::DeferredQuietHours,
                0,
                &["stewardship".into()],
                "Stewardship owner cards held during quiet hours.",
                now_ms,
            );
        }
    } else {
        for f in &findings {
            let card = build_owner_card(&bot_id, f, now_ms);
            if store.open_stewardship_card(
                &f.cause_key,
                f.cause_kind,
                &f.entity_id,
                card,
                &f.summary,
                now_ms,
            )? {
                report.cards_opened += 1;
            }
        }
    }

    if report.cards_opened > 0 || report.cards_auto_closed > 0 {
        publish_status_change(host, store);
    }
    Ok(report)
}
