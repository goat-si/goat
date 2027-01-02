//! The running tasks of one engine session, in start order.

use goat2_contracts::{
    EngineDriver, ItemId, LiveWorkItem, LiveWorkKind, RunId, TurnItem, TurnItemBody,
    TurnItemStatus, WorkflowRunSnapshot, secret::MAX_MANAGED_SECRET_VALUE_BYTES,
    workflow::WORKFLOW_PATH_MAX_CHARS,
};

use super::{KEPT, SubagentReport};
use crate::SubagentUpdateDetail;

/// Characters kept of one text of a running task: the longest secret past the longest text a frame
/// shows, so a value registered later is still recognised whole where the shown part ends.
const TEXT_KEPT: usize = WORKFLOW_PATH_MAX_CHARS + MAX_MANAGED_SECRET_VALUE_BYTES;
/// UTF-16 units of a task id, as a native `stop_agents` target bounds it. Work under a longer one
/// could not be addressed, so it is not shown.
const TASK_ID_MAX_UTF16: usize = 256;
/// UTF-16 units of a turn item id kept with a task.
const ITEM_ID_MAX_UTF16: usize = 1024;

/// What a task heard of for the first time belongs to.
pub struct NewWork {
    pub driver: EngineDriver,
    pub run_id: Option<RunId>,
}

/// What a report about a task did to the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkChange {
    Same,
    Changed,
    /// The task with this id ended.
    Ended(String),
    /// Too much runs already: the task is not listed.
    Full,
}

#[derive(Debug, Default)]
pub struct NativeWorkList(Vec<LiveWorkItem>);

impl NativeWorkList {
    pub fn items(&self) -> &[LiveWorkItem] {
        &self.0
    }

    /// Whether `parent` is the item, or the task id, of a running task.
    pub fn runs_item(&self, parent: &ItemId) -> bool {
        self.0
            .iter()
            .any(|work| work.item_id.as_ref() == Some(parent) || work.task_id == parent.as_str())
    }

    pub fn workflow(&self, task_id: &str) -> Option<&WorkflowRunSnapshot> {
        let work = self.0.iter().find(|work| work.task_id == task_id)?;
        work.workflow.as_deref()
    }

    pub fn progress_and_duration(&self, task_id: &str) -> (Option<&str>, Option<u64>) {
        let Some(work) = self.0.iter().find(|work| work.task_id == task_id) else {
            return (None, None);
        };
        (work.progress.as_deref(), work.duration_ms)
    }

    /// The item of a subagent started.
    pub fn start(
        &mut self,
        item: &TurnItem,
        new: Option<NewWork>,
        now: &str,
        clean: impl Fn(&mut String),
    ) -> WorkChange {
        let TurnItemBody::Subagent {
            subagent_id,
            prompt,
            progress,
            duration_ms,
            workflow,
            ..
        } = &item.body
        else {
            return WorkChange::Same;
        };
        let detail = SubagentUpdateDetail {
            workflow: workflow.as_deref().cloned(),
            duration_ms: *duration_ms,
            ..SubagentUpdateDetail::default()
        };
        self.change(subagent_id, new, now, clean, |work| {
            work.status = item.status.clone();
            work.item_id = Some(item.id.clone())
                .filter(|id| id.as_str().encode_utf16().count() <= ITEM_ID_MAX_UTF16);
            set(&mut work.run_id, item.run_id.clone());
            // An update names the work better than the first line of its prompt.
            if item.title.is_some() || work.title.is_none() {
                let first = prompt.lines().find(|line| !line.trim().is_empty());
                work.title = item.title.clone().or(first.map(|line| line.trim().into()));
            }
            set(&mut work.progress, progress.clone());
            apply_detail(work, detail);
        })
    }

    /// Change one task, or add it as `new`. The texts stay whole for a later redaction:
    /// [LiveWorkItem::normalize] cuts them as they leave the host.
    pub fn change(
        &mut self,
        task_id: &str,
        new: Option<NewWork>,
        now: &str,
        clean: impl Fn(&mut String),
        change: impl FnOnce(&mut LiveWorkItem),
    ) -> WorkChange {
        if task_id.is_empty() || task_id.encode_utf16().count() > TASK_ID_MAX_UTF16 {
            return WorkChange::Same;
        }
        let at = self.0.iter().position(|work| work.task_id == task_id);
        let before = at.map(|at| self.0[at].clone());
        let mut work = match (&before, new) {
            (Some(work), _) => work.clone(),
            (None, _) if self.0.len() >= KEPT => return WorkChange::Full,
            (None, Some(new)) => new_work(task_id, new, now),
            (None, None) => return WorkChange::Same,
        };
        change(&mut work);
        if work.workflow.is_some() {
            work.kind = LiveWorkKind::Workflow;
        }
        work.limit_lists();
        work.for_each_text(|text| {
            if let Some((end, _)) = text.char_indices().nth(TEXT_KEPT) {
                text.truncate(end);
            }
            clean(text);
        });
        if before.as_ref() == Some(&work) {
            return WorkChange::Same;
        }
        now.clone_into(&mut work.updated_at);
        match at {
            Some(at) => self.0[at] = work,
            None => self.0.push(work),
        }
        WorkChange::Changed
    }

    /// Keep only these tasks. Returns the ids of the others.
    pub fn retain(&mut self, keep: impl Fn(&LiveWorkItem) -> bool) -> Vec<String> {
        let (kept, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.0).into_iter().partition(keep);
        self.0 = kept;
        gone.into_iter().map(|work| work.task_id).collect()
    }
}

fn new_work(task_id: &str, new: NewWork, now: &str) -> LiveWorkItem {
    LiveWorkItem {
        task_id: task_id.to_owned(),
        kind: LiveWorkKind::Subagent,
        driver: new.driver,
        status: TurnItemStatus::Running,
        item_id: None,
        run_id: new.run_id,
        parent_task_id: None,
        title: None,
        progress: None,
        workflow: None,
        last_tool_name: None,
        last_tool_summary: None,
        tokens: None,
        tool_calls: None,
        duration_ms: None,
        transcript_path: None,
        started_at: now.to_owned(),
        updated_at: now.to_owned(),
    }
}

fn set<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

/// What one update said of a task. Fields it left out keep what an earlier one said.
pub(super) fn apply_report(work: &mut LiveWorkItem, report: SubagentReport, run_id: Option<RunId>) {
    work.status = report.status;
    set(&mut work.run_id, run_id);
    set(&mut work.title, report.title);
    set(&mut work.progress, report.progress);
    if let Some(detail) = report.detail {
        apply_detail(work, *detail);
    }
}

fn apply_detail(work: &mut LiveWorkItem, detail: SubagentUpdateDetail) {
    set(&mut work.parent_task_id, detail.parent_task_id);
    set(&mut work.workflow, detail.workflow.map(Box::new));
    set(&mut work.last_tool_name, detail.last_tool_name);
    set(&mut work.last_tool_summary, detail.last_tool_summary);
    set(&mut work.tokens, detail.tokens);
    set(&mut work.tool_calls, detail.tool_calls);
    set(&mut work.duration_ms, detail.duration_ms);
    set(&mut work.transcript_path, detail.transcript_path);
}
