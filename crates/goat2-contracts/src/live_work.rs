//! The native subagents and workflows of one thread that run now (`thread_live_work`).
//!
//! Live only, never logged. The finished work arrives as an `item.completed` line.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{ItemId, RunId};
use crate::turn_item::TurnItemStatus;
use crate::workflow::{
    WORKFLOW_AGENTS_MAX, WORKFLOW_NAME_MAX_CHARS, WORKFLOW_PATH_MAX_CHARS, WORKFLOW_TEXT_MAX_CHARS,
    WorkflowRunSnapshot, clamp,
};

/// Most tasks one `thread_live_work` lists. `total` counts all of them.
pub const LIVE_WORK_ITEMS_MAX: usize = 64;
/// Workflow agents one `thread_live_work` lists over all its workflows.
pub const LIVE_WORK_AGENTS_MAX: usize = 128;

crate::open_enum! {
    /// What a running task is.
    pub enum LiveWorkKind {
        Subagent => "subagent",
        Workflow => "workflow",
    }
}

/// One native subagent or workflow that runs now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveWorkItem {
    /// The engine's id: `subagentId` of the finished item and of a native `stop_agents` target.
    pub task_id: String,
    pub kind: LiveWorkKind,
    /// `driver` of a native `stop_agents` target.
    pub driver: crate::card::EngineDriver,
    pub status: TurnItemStatus,
    /// The turn item of this work, once the engine named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<ItemId>,
    /// The run that started it, which may have ended. `expectedRunId` of a native stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    /// The task that started this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<WorkflowRunSnapshot>")]
    #[schemars(with = "Option<WorkflowRunSnapshot>")]
    pub workflow: Option<Box<WorkflowRunSnapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_tool_summary: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tool_calls: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transcript_path: Option<String>,
    /// When the host first heard of it, RFC 3339.
    pub started_at: String,
    pub updated_at: String,
}

impl LiveWorkItem {
    /// Counts the agents and applies the bounds of lists and ids. The texts stay whole
    /// ([WorkflowRunSnapshot::limit_lists]).
    pub fn limit_lists(&mut self) {
        if let Some(parent) = &mut self.parent_task_id {
            clamp(parent, WORKFLOW_PATH_MAX_CHARS);
        }
        if let Some(workflow) = &mut self.workflow {
            workflow.limit_lists();
        }
    }

    /// Applies every bound of one task.
    pub fn normalize(&mut self) {
        self.limit_lists();
        for text in [&mut self.title, &mut self.last_tool_name] {
            text.iter_mut()
                .for_each(|text| clamp(text, WORKFLOW_NAME_MAX_CHARS));
        }
        for text in [&mut self.progress, &mut self.last_tool_summary] {
            text.iter_mut()
                .for_each(|text| clamp(text, WORKFLOW_TEXT_MAX_CHARS));
        }
        if let Some(path) = &mut self.transcript_path {
            clamp(path, WORKFLOW_PATH_MAX_CHARS);
        }
        if let Some(workflow) = &mut self.workflow {
            workflow.normalize();
        }
    }

    /// Every free-form text of the task, for redaction. The ids that address it are left out.
    pub fn for_each_text(&mut self, mut edit: impl FnMut(&mut String)) {
        for text in [
            &mut self.title,
            &mut self.progress,
            &mut self.last_tool_name,
            &mut self.last_tool_summary,
            &mut self.transcript_path,
        ] {
            text.iter_mut().for_each(&mut edit);
        }
        if let Some(workflow) = &mut self.workflow {
            workflow.for_each_text(edit);
        }
    }
}

/// All running native work of one thread. Each one replaces the one before it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadLiveWork {
    /// Grows with every change while the host runs.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub revision: u64,
    /// In start order. Empty: nothing runs.
    #[schemars(length(max = 64))]
    pub items: Vec<LiveWorkItem>,
    /// Running tasks, also the ones left out of `items`.
    pub total: u32,
}

impl ThreadLiveWork {
    /// The frame as it leaves the host: `redact` sees every text whole, and only then is each cut to
    /// its limit, so no part of a secret is left where a text ends.
    pub fn outgoing(&self, redact: impl Fn(&mut String)) -> Self {
        let mut work = self.clone();
        for item in &mut work.items {
            item.for_each_text(&redact);
            item.normalize();
        }
        work
    }

    /// The frame for `items` (in start order, their agents counted) within the bounds of its lists.
    /// [LiveWorkItem::normalize] applies those of the texts.
    pub fn bounded(revision: u64, mut items: Vec<LiveWorkItem>) -> Self {
        let total = u32::try_from(items.len()).unwrap_or(u32::MAX);
        items.truncate(LIVE_WORK_ITEMS_MAX);
        let workflows = items.iter().filter(|item| item.workflow.is_some()).count();
        let each = (LIVE_WORK_AGENTS_MAX / workflows.max(1)).min(WORKFLOW_AGENTS_MAX);
        for workflow in items.iter_mut().filter_map(|item| item.workflow.as_mut()) {
            workflow.limit_agents(each);
        }
        Self {
            revision,
            items,
            total,
        }
    }
}
