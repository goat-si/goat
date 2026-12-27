//! The native subagents and workflows that run in one open thread (`thread_live_work`).

use goat2_contracts::{
    LiveWorkItem, LiveWorkKind, StopAgentTarget, ThreadLiveWork, TurnItemStatus,
};

use super::view::{WorkflowRunViewModel, project_workflow_run};

/// One running task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveWorkView {
    pub task_id: String,
    pub kind: LiveWorkKind,
    pub status: TurnItemStatus,
    /// The timeline row of the same work, once the engine named one.
    pub item_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub title: Option<String>,
    pub progress: Option<String>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u32>,
    pub duration_ms: Option<u64>,
    pub started_at: String,
    /// None when the host does not know the run that started it.
    pub stop_target: Option<StopAgentTarget>,
    pub workflow: Option<WorkflowRunViewModel>,
}

pub fn project_live_work(work: &ThreadLiveWork) -> Vec<LiveWorkView> {
    work.items.iter().map(view).collect()
}

fn view(item: &LiveWorkItem) -> LiveWorkView {
    let stop_target = item
        .run_id
        .clone()
        .map(|expected_run_id| StopAgentTarget::Native {
            driver: item.driver.clone(),
            subagent_id: item.task_id.clone(),
            expected_run_id,
        });
    LiveWorkView {
        task_id: item.task_id.clone(),
        kind: item.kind.clone(),
        status: item.status.clone(),
        item_id: item.item_id.as_ref().map(|id| id.as_str().to_owned()),
        parent_task_id: item.parent_task_id.clone(),
        title: item.title.clone(),
        progress: item.progress.clone(),
        last_tool_name: item.last_tool_name.clone(),
        last_tool_summary: item.last_tool_summary.clone(),
        tokens: item.tokens,
        tool_calls: item.tool_calls,
        duration_ms: item.duration_ms,
        started_at: item.started_at.clone(),
        workflow: item
            .workflow
            .as_deref()
            .map(|run| project_workflow_run(run, stop_target.clone())),
        stop_target,
    }
}

/// The running work of one open thread, fed by one subscription at a time.
#[derive(Debug, Default)]
pub struct ThreadLiveWorkState {
    sub_id: Option<String>,
    work: ThreadLiveWork,
}

impl ThreadLiveWorkState {
    /// A `subscribe_thread` with this id was sent. The host sends its running work again, so what an
    /// earlier subscription showed goes.
    pub fn subscribed(&mut self, sub_id: &str) {
        *self = Self {
            sub_id: Some(sub_id.to_owned()),
            work: ThreadLiveWork::default(),
        };
    }

    /// The connection or the subscription ended.
    pub fn disconnected(&mut self) {
        *self = Self::default();
    }

    /// Takes the work of a frame. False for another subscription and for a list older than the one
    /// shown.
    pub fn apply(&mut self, sub_id: &str, work: ThreadLiveWork) -> bool {
        if self.sub_id.as_deref() != Some(sub_id) || work.revision < self.work.revision {
            return false;
        }
        self.work = work;
        true
    }

    pub fn views(&self) -> Vec<LiveWorkView> {
        project_live_work(&self.work)
    }

    /// Running tasks the host left out of its list.
    pub fn hidden_count(&self) -> u32 {
        let listed = u32::try_from(self.work.items.len()).unwrap_or(u32::MAX);
        self.work.total.saturating_sub(listed)
    }
}
