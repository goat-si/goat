//! Started items whose end the host may have to store itself.

use goat2_contracts::{
    ItemId, RunId, TurnItem, TurnItemBody, TurnItemStatus, WorkflowRunSnapshot, WorkflowRunStatus,
};

use super::KEPT;

/// Rows of started items that did not complete yet.
#[derive(Debug, Default)]
pub struct StartedRows {
    /// Started outside a running turn. No run's end clears them for a client.
    background: Vec<TurnItem>,
    /// Subagents started in their turn. Those that outlive it stay running for clients.
    turn: Vec<TurnItem>,
}

/// The task id of a subagent's row.
pub(super) fn task_of(item: &TurnItem) -> Option<&str> {
    match &item.body {
        TurnItemBody::Subagent { subagent_id, .. } => Some(subagent_id),
        _ => None,
    }
}

pub(super) fn is_terminal(status: &TurnItemStatus) -> bool {
    use TurnItemStatus as S;
    matches!(
        status,
        S::Completed | S::Failed | S::Cancelled | S::Interrupted
    )
}

impl StartedRows {
    /// The items no end of the `active` run clears. Of the subagents, only those that still run.
    pub fn outlived(&self, active: Option<&RunId>, runs: impl Fn(&str) -> bool) -> Vec<ItemId> {
        let earlier = (self.turn.iter())
            .filter(|row| row.run_id.as_ref() != active && task_of(row).is_some_and(&runs));
        let rows = self.background.iter().chain(earlier);
        rows.map(|row| row.id.clone()).collect()
    }

    pub fn note(&mut self, item: &TurnItem, active: Option<&RunId>) {
        self.forget(&item.id);
        let rows = if item.run_id.as_ref() != active {
            &mut self.background
        } else if task_of(item).is_some() {
            &mut self.turn
        } else {
            return;
        };
        if rows.len() < KEPT {
            rows.push(item.clone());
        }
    }

    /// The item completed.
    pub fn forget(&mut self, id: &ItemId) {
        self.background.retain(|row| row.id != *id);
        self.turn.retain(|row| row.id != *id);
    }

    /// The engine reported the status (and optional partial progress/duration) of a subagent.
    pub fn report(
        &mut self,
        task_id: &str,
        status: &TurnItemStatus,
        progress: Option<&str>,
        duration_ms: Option<u64>,
    ) {
        let progress = progress.map(str::trim).filter(|s| !s.is_empty());
        for row in self.background.iter_mut().chain(&mut self.turn) {
            if task_of(row) == Some(task_id) {
                row.status = status.clone();
                if let TurnItemBody::Subagent {
                    progress: row_progress,
                    duration_ms: row_duration,
                    ..
                } = &mut row.body
                {
                    if let Some(text) = progress {
                        *row_progress = Some(text.to_owned());
                    }
                    if let Some(ms) = duration_ms {
                        *row_duration = Some(ms);
                    }
                }
            }
        }
    }

    /// A turn ended: of its subagents, those that are `held` are kept. They still run, or their
    /// finished item is still to come.
    pub fn end_turn(&mut self, held: impl Fn(&str) -> bool) {
        self.turn.retain(|row| task_of(row).is_some_and(&held));
    }

    /// The session is gone, and with it all that ran in it: the rows to complete.
    pub fn end_session(&mut self) -> Vec<TurnItem> {
        let mut rows = std::mem::take(&mut self.background);
        rows.append(&mut self.turn);
        rows
    }

    /// The rows `run` still has of a subagent that finished under another item id.
    pub fn take_other_rows(&mut self, run: &RunId, task_id: &str) -> Vec<TurnItem> {
        let mut rows = Vec::new();
        for of in [&mut self.background, &mut self.turn] {
            rows.extend(of.extract_if(.., |row| {
                row.run_id.as_ref() == Some(run) && task_of(row) == Some(task_id)
            }));
        }
        rows
    }

    /// A subagent of `run` ended: the subagents it started and the rows it started outside the turn,
    /// which no other event ends. Rows of the same task in another run stay.
    pub fn take_children(
        &mut self,
        run: &RunId,
        task_id: &str,
        item_ids: &[ItemId],
    ) -> Vec<TurnItem> {
        let mut gone = Vec::new();
        for rows in [&mut self.background, &mut self.turn] {
            gone.extend(rows.extract_if(.., |row| {
                let parent = row.parent_item_id.as_ref();
                row.run_id.as_ref() == Some(run)
                    && parent.is_some_and(|id| item_ids.contains(id) || id.as_str() == task_id)
            }));
        }
        gone
    }

    /// A subagent whose finished item never came: its own row.
    pub fn take_task(&mut self, task_id: &str) -> Option<TurnItem> {
        let of_task = |row: &mut TurnItem| task_of(row) == Some(task_id);
        let turn = self.turn.extract_if(.., of_task).last();
        self.background.extract_if(.., of_task).last().or(turn)
    }
}

/// Make a started row the finished item it is stored as: ended as the engine reported, else
/// interrupted, preserving accumulated partial/prior subagent output, duration, and workflow state.
pub fn settle_row(
    item: &mut TurnItem,
    shown: Option<&WorkflowRunSnapshot>,
    last_progress: Option<&str>,
    last_duration_ms: Option<u64>,
    now: &str,
) {
    use TurnItemStatus as S;
    if !matches!(
        item.status,
        S::Completed | S::Failed | S::Cancelled | S::Interrupted
    ) {
        item.status = S::Interrupted;
    }
    match &mut item.body {
        TurnItemBody::AssistantMessage { streaming, .. }
        | TurnItemBody::Reasoning { streaming, .. }
        | TurnItemBody::ProposedPlan { streaming, .. } => *streaming = false,
        TurnItemBody::Subagent {
            progress,
            result,
            duration_ms,
            workflow,
            ..
        } => {
            if let Some(text) = last_progress.map(str::trim).filter(|s| !s.is_empty()) {
                *progress = Some(text.to_owned());
            }
            if let Some(ms) = last_duration_ms {
                *duration_ms = Some(ms);
            }
            if matches!(item.status, S::Interrupted | S::Cancelled | S::Failed)
                && let Some(partial) = progress.as_deref().map(str::trim).filter(|s| !s.is_empty())
            {
                match result.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    None => *result = Some(partial.to_owned()),
                    Some(prior) if !prior.contains(partial) => {
                        *result = Some(format!("{prior}\n\n{partial}"));
                    }
                    Some(_) => {}
                }
            }
            if let Some(shown) = shown {
                *workflow = Some(Box::new(shown.clone()));
            }
            if let Some(run) = workflow.as_mut().filter(|run| !run.status.is_terminal()) {
                run.status = match item.status {
                    S::Completed => WorkflowRunStatus::Completed,
                    S::Failed => WorkflowRunStatus::Failed,
                    S::Cancelled => WorkflowRunStatus::Cancelled,
                    _ => WorkflowRunStatus::Interrupted,
                };
            }
        }
        _ => {}
    }
    item.completed_at = Some(now.to_owned());
    now.clone_into(&mut item.updated_at);
}
