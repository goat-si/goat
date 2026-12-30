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

/// The list that is current after these, oldest first. One without steps ends the list with its plan id.
fn current_list<'c, 'a>(
    lists: impl Iterator<Item = &'c CandidateTodo<'a>>,
) -> Option<&'c CandidateTodo<'a>>
where
    'a: 'c,
{
    lists.fold(None, |current: Option<&CandidateTodo<'_>>, list| {
        if !list.steps.is_empty() {
            Some(list)
        } else {
            current.filter(|current| current.plan_id != list.plan_id)
        }
    })
}

/// Projects the latest visible `todo_list` snapshot from a thread's classified log lines.
///
/// Ordering & visibility rules (matching Web `deriveComposerTasksPresentation`):
/// 1. A list written without steps is over: the agent emptied or removed it. It ends the list with the same plan id if
///    that one is current, and changes nothing otherwise.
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
    let mut candidates: Vec<CandidateTodo<'_>> = Vec::new();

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
        candidates.push(CandidateTodo {
            item_id: item_id.as_str(),
            plan_id: plan_id.as_str(),
            run_id: run_id.as_deref(),
            seq: line.seq,
            order_index,
            explanation: explanation.as_deref(),
            steps: steps.as_slice(),
        });
    }
    candidates.sort_by_key(|list| (list.seq, list.order_index));
    let of_latest_run =
        |list: &&CandidateTodo<'_>| latest_run_id.is_some() && list.run_id == latest_run_id;
    // A run that had a list and ended it does not bring back one of an earlier run.
    let has_own = (candidates.iter().filter(of_latest_run)).any(|list| !list.steps.is_empty());
    let chosen = if has_own {
        current_list(candidates.iter().filter(of_latest_run))?
    } else {
        current_list(candidates.iter())?
    };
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
