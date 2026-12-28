//! Shared `todo_list` / plan checklist persistence & snapshot projection across thread reloads.
//!
//! Mirrors Web's `deriveComposerTasksPresentation` (`apps/web/src/composer/threadComposerBanners.ts`)
//! so Native iOS and Native Android hydrate identical task checklists from persisted log lines
//! without depending on an extra `get_turn_item` RPC after reload.

use super::log_lines::{ProjectedLogEvent, ProjectedLogLine};
use super::turn_items::{ProjectedPlanStep, ProjectedPlanStepStatus, ProjectedTurnItem};
use serde::{Deserialize, Serialize};

/// Latest persisted `todo_list` snapshot projected from a thread page's log lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedTodoListSnapshot {
    pub item_id: String,
    pub plan_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    pub steps: Vec<ProjectedPlanStep>,
    pub completed_count: u32,
    pub total_count: u32,
    /// Active headline step: first running, else first pending, else last step.
    pub current_step: String,
    /// `true` while the emitting run is still active.
    pub is_live: bool,
}

#[derive(Debug, Clone)]
struct CandidateTodo<'a> {
    item_id: &'a str,
    plan_id: &'a str,
    run_id: Option<&'a str>,
    seq: Option<u64>,
    order_index: usize,
    explanation: Option<&'a str>,
    steps: &'a [ProjectedPlanStep],
}

fn candidate_is_newer(cand: &CandidateTodo<'_>, best: &CandidateTodo<'_>) -> bool {
    match (cand.seq, best.seq) {
        (Some(c), Some(b)) if c != b => c > b,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => cand.order_index >= best.order_index,
    }
}

/// Projects the latest visible `todo_list` snapshot from a thread's classified log lines.
///
/// Ordering & visibility rules (matching Web `deriveComposerTasksPresentation`):
/// 1. Only non-empty `todo_list` items participate.
/// 2. Higher `seq` always wins even when pages are merged out of order; ties prefer later index.
/// 3. If a `latest_run_id` is active and has its own `todo_list`, it takes precedence over earlier runs.
/// 4. Settled lists where every step is completed are hidden (`None`) unless the emitting run is live (`is_busy`).
/// 5. Unfinished lists from a prior run are hidden once a newer run starts unless `keeps_list_across_runs`
///    is `true` (Claude Agent keeps its task list across runs).
pub fn project_latest_todo_list(
    lines: &[ProjectedLogLine],
    latest_run_id: Option<&str>,
    is_busy: bool,
    keeps_list_across_runs: bool,
) -> Option<ProjectedTodoListSnapshot> {
    let mut best_overall: Option<CandidateTodo<'_>> = None;
    let mut best_for_latest_run: Option<CandidateTodo<'_>> = None;

    for (order_index, line) in lines.iter().enumerate() {
        let ProjectedLogEvent::ItemCompleted {
            item_id,
            run_id,
            item:
                ProjectedTurnItem::TodoList {
                    plan_id,
                    explanation,
                    steps,
                    ..
                },
            ..
        } = &line.event
        else {
            continue;
        };
        if steps.is_empty() {
            continue;
        }
        let cand = CandidateTodo {
            item_id: item_id.as_str(),
            plan_id: plan_id.as_str(),
            run_id: run_id.as_deref(),
            seq: line.seq,
            order_index,
            explanation: explanation.as_deref(),
            steps: steps.as_slice(),
        };
        if best_overall
            .as_ref()
            .is_none_or(|prev| candidate_is_newer(&cand, prev))
        {
            best_overall = Some(cand.clone());
        }
        if let Some(target_run) = latest_run_id
            && cand.run_id == Some(target_run)
            && best_for_latest_run
                .as_ref()
                .is_none_or(|prev| candidate_is_newer(&cand, prev))
        {
            best_for_latest_run = Some(cand);
        }
    }

    let chosen = best_for_latest_run.or(best_overall)?;
    let belongs_to_current_run = match (chosen.run_id, latest_run_id) {
        (Some(c), Some(l)) => c == l,
        _ => true,
    };
    let completed_count = chosen
        .steps
        .iter()
        .filter(|s| s.status == ProjectedPlanStepStatus::Completed)
        .count() as u32;
    let total_count = chosen.steps.len() as u32;
    let is_live = is_busy && belongs_to_current_run;

    if !is_live && completed_count == total_count {
        return None;
    }
    if !belongs_to_current_run && !keeps_list_across_runs {
        return None;
    }

    let current_step = chosen
        .steps
        .iter()
        .find(|s| s.status == ProjectedPlanStepStatus::Running)
        .or_else(|| {
            chosen
                .steps
                .iter()
                .find(|s| s.status == ProjectedPlanStepStatus::Pending)
        })
        .or_else(|| chosen.steps.last())
        .map(|s| s.text.clone())
        .unwrap_or_default();

    Some(ProjectedTodoListSnapshot {
        item_id: chosen.item_id.to_owned(),
        plan_id: chosen.plan_id.to_owned(),
        run_id: chosen.run_id.map(str::to_owned),
        seq: chosen.seq,
        explanation: chosen.explanation.map(str::to_owned),
        steps: chosen.steps.to_vec(),
        completed_count,
        total_count,
        current_step,
        is_live,
    })
}
