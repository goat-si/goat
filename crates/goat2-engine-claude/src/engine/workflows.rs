//! Live Claude workflow runs (`local_workflow` tasks): what keeps the process alive for them, what
//! the host sees of them, and how they end.
//!
//! A run lives inside the CLI process, long past the turn that launched it. Its members are not
//! tool calls of their own, so the run is followed by task id and each member by agent id.

use super::contained_file::{resolved_folder, run_output_file};
use super::workflow_events::Announced;
use super::workflow_model::{WorkflowAgentState, name};
use super::workflow_progress::{AgentKey, WorkflowProgress};
use super::*;
use goat2_engine_api::SubagentUpdateDetail;

/// How long the process is kept after a run ended, for the summary turn Claude then starts on its
/// own. Monotonic, and it always runs out, so a CLI that starts none is not kept for good.
pub(super) const WAKE_LEASE: Duration = Duration::from_secs(45);
/// How long a run Claude's task list no longer names may still report its end: Claude can send an
/// empty list before the closing notification. It counts as running until then.
pub(super) const REPORT_GRACE: Duration = Duration::from_secs(45);
/// Ended runs whose members, transcripts and resume handles stay readable.
const MAX_FINISHED_WORKFLOWS: usize = 32;
/// Why the runs of a process end when a new one takes its place.
const REPLACED: &str = "a new Claude process was started";
/// The end reason of a run whose Claude process went away under it.
pub(super) const SESSION_RESTARTED: &str = "session_restarted";

/// Where a run's files are and how to resume it, from the launch result.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct WorkflowLaunch {
    pub(super) task_id: Option<String>,
    pub(super) run_id: Option<String>,
    pub(super) name: Option<String>,
    pub(super) transcript_dir: Option<String>,
    pub(super) script_path: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct WorkflowEnd {
    pub(super) status: TurnItemStatus,
    /// Why, when the run did not simply finish.
    pub(super) reason: Option<String>,
    /// Claude's own closing summary.
    pub(super) summary: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct LiveWorkflow {
    pub(super) task_id: String,
    /// Claude's id of this run of the task; a resumed task gets a new, higher one.
    pub(super) task_run: Option<String>,
    pub(super) parent_task_id: Option<String>,
    /// The id the host knows that parent by.
    pub(super) parent_id: Option<String>,
    pub(super) tool_use_id: Option<String>,
    /// The turn that launched it.
    pub(super) turn_id: Option<String>,
    /// Its id in `SubagentUpdate` and in its finished item.
    pub(super) subagent_id: String,
    /// The launching call, while its item is still open.
    pub(super) call: Option<ToolCall>,
    pub(super) launch: WorkflowLaunch,
    pub(super) output_file: Option<String>,
    pub(super) progress: WorkflowProgress,
    pub(super) end: Option<WorkflowEnd>,
    pub(super) stopped_by_user: bool,
    pub(super) paused: bool,
    pub(super) seen_in_roster: bool,
    /// Its closing report is overdue then ([REPORT_GRACE]).
    pub(super) report_due: Option<tokio::time::Instant>,
    pub(super) process_ended: bool,
    pub(super) sent: Option<(TurnItemStatus, Option<String>, SubagentUpdateDetail)>,
    /// A hash of each member's last entry as Claude sent it, by place in the script.
    entries: HashMap<u64, u64>,
    /// Every id the host was told of a member under.
    pub(super) announced: BTreeMap<String, Announced>,
}

impl LiveWorkflow {
    fn new(task_id: String, tool_use_id: Option<String>) -> Self {
        Self {
            subagent_id: tool_use_id.clone().unwrap_or_else(|| task_id.clone()),
            launch: WorkflowLaunch {
                task_id: Some(task_id.clone()),
                ..Default::default()
            },
            task_id,
            task_run: None,
            parent_task_id: None,
            parent_id: None,
            tool_use_id,
            turn_id: None,
            call: None,
            output_file: None,
            progress: WorkflowProgress::default(),
            end: None,
            stopped_by_user: false,
            paused: false,
            seen_in_roster: false,
            report_due: None,
            process_ended: false,
            sent: None,
            entries: HashMap::new(),
            announced: BTreeMap::new(),
        }
    }

    /// Takes the ids and names a task frame or roster entry states.
    fn note(&mut self, message: &Value) {
        if let Some(run) = protocol::str_field(message, "run_id") {
            self.task_run = Some(run);
        }
        if let Some(parent) = protocol::str_field(message, "parent_task_id") {
            self.parent_task_id = Some(parent);
        }
        if let Some(tool_use_id) = protocol::str_field(message, "tool_use_id") {
            self.bind_tool(tool_use_id);
        }
        if let Some(name) = name(message.get("workflow_name")) {
            self.launch.name = Some(name);
        }
    }

    /// The host keeps the id it first heard, so only an unannounced run takes the call's id.
    fn bind_tool(&mut self, tool_use_id: String) {
        if self.tool_use_id.is_none() {
            if self.sent.is_none() {
                self.subagent_id.clone_from(&tool_use_id);
            }
            self.tool_use_id = Some(tool_use_id);
        }
    }

    /// Whether `message` names an older run of this task than the one followed here.
    fn is_late(&self, message: &Value) -> bool {
        matches!(
            (message.get("run_id").and_then(Value::as_str), &self.task_run),
            (Some(theirs), Some(ours)) if theirs < ours.as_str()
        )
    }

    /// Claude sends every member with each change. One that says what it said last time is left out
    /// before the costly redaction. An entry the stop marked stays: it vouches for the others.
    fn drop_repeated_members(&mut self, frame: &mut Value) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if self.is_late(frame) {
            return;
        }
        let Some(Value::Array(entries)) = frame.get_mut("workflow_progress") else {
            return;
        };
        entries.retain(|entry| {
            let Some(index) = entry.get("index").and_then(Value::as_u64) else {
                return true;
            };
            if entry.get("type").and_then(Value::as_str) != Some("workflow_agent")
                || entry.get("endedWithRun").is_some()
            {
                return true;
            }
            let mut hasher = DefaultHasher::new();
            entry.to_string().hash(&mut hasher);
            let now = hasher.finish();
            self.entries.insert(index, now) != Some(now)
        });
    }

    /// Whether a start frame opens this ended task again.
    fn reopened_by(&self, message: &Value) -> bool {
        self.process_ended
            || message
                .get("run_id")
                .and_then(Value::as_str)
                .is_some_and(|run| self.task_run.as_deref().is_some_and(|ours| run > ours))
    }

    fn owns_agent(&self, task_id: &str) -> bool {
        self.progress.agent(task_id).is_some()
    }

    /// The member the host knows as `subagent_id`.
    pub(super) fn member(&self, subagent_id: &str) -> Option<&AgentKey> {
        self.announced
            .get(subagent_id)
            .map(|told| &told.member)
            .filter(|key| self.progress.agents.contains_key(key))
            .or_else(|| {
                self.progress
                    .agents
                    .iter()
                    .find(|(_, agent)| agent.agent_id.as_deref() == Some(subagent_id))
                    .map(|(key, _)| key)
            })
    }

    pub(super) fn status(&self) -> TurnItemStatus {
        match &self.end {
            Some(end) => end.status.clone(),
            None if self.paused => TurnItemStatus::Waiting,
            None => TurnItemStatus::Running,
        }
    }
}

fn is_workflow_task(task: &Value) -> bool {
    task.get("task_type").and_then(Value::as_str) == Some("local_workflow")
}

fn terminal_status(status: Option<&str>) -> Option<TurnItemStatus> {
    match status? {
        "completed" => Some(TurnItemStatus::Completed),
        "failed" => Some(TurnItemStatus::Failed),
        "stopped" | "killed" | "cancelled" | "deleted" => Some(TurnItemStatus::Cancelled),
        _ => None,
    }
}

/// The run a tool result launched. None for a result that launched none (a syntax error, or an
/// ordinary subagent).
pub(super) fn parse_launch(tool_name: &str, result: Option<&Value>) -> Option<WorkflowLaunch> {
    let result = result?;
    let text =
        |field: &str| protocol::str_field(result, field).filter(|value| !value.trim().is_empty());
    if text("error").is_some() {
        return None;
    }
    let launched = matches!(
        result.get("status").and_then(Value::as_str),
        Some("async_launched" | "remote_launched")
    );
    let is_workflow = text("taskType").as_deref() == Some("local_workflow")
        || (items::is_workflow_tool(tool_name) && (launched || text("runId").is_some()));
    is_workflow.then(|| WorkflowLaunch {
        task_id: text("taskId"),
        run_id: text("runId"),
        name: name(result.get("workflowName")),
        transcript_dir: text("transcriptDir").and_then(|dir| resolved_folder(&dir)),
        script_path: text("scriptPath"),
    })
}

/// Ends kept of tasks nothing is known about yet.
const MAX_EARLY_ENDS: usize = 64;

impl State {
    /// Remembers the end of a task Claude has not introduced: its start may still be on its way, and
    /// a run opened after its own end would never end again.
    fn keep_early_end(&mut self, task_id: &str, subtype: &str, message: &Value) {
        let status = match subtype {
            "task_notification" => Some("stopped"),
            "task_updated" => message
                .get("patch")
                .and_then(|patch| patch.get("status"))
                .and_then(Value::as_str),
            _ => None,
        };
        if terminal_status(status).is_none() || self.tasks.contains_key(task_id) {
            return;
        }
        // The closing notification says more than the update before it.
        if let Some(known) = self.early_ends.iter_mut().find(|(id, _)| id == task_id) {
            if subtype == "task_notification" {
                known.1 = message.clone();
            }
            return;
        }
        if self.early_ends.len() >= MAX_EARLY_ENDS {
            self.early_ends.pop_front();
        }
        self.early_ends
            .push_back((task_id.to_owned(), message.clone()));
    }

    /// Whether work still runs inside the process that would die with it. Ask after
    /// [Inner::settle_overdue_workflows]: a run holds the process until it hands over its commands.
    pub(super) fn holds_background_work(&self) -> bool {
        !self.async_subagents.is_empty()
            || !self.background_commands.is_empty()
            || !self.scheduled_tasks.is_empty()
            || !self.live_subagent_tasks.is_empty()
            || !self.active_workflows.is_empty()
            // A held wake is Claude's own turn after background work, and a lease waits for one.
            || self.wake.is_some()
            || self
                .wake_lease
                .is_some_and(|until| tokio::time::Instant::now() < until)
    }

    /// The process ended (or a new one opens): nothing it ran is alive.
    pub(super) fn forget_process_work(&mut self) {
        self.background_commands.clear();
        self.scheduled_tasks.clear();
        self.live_subagent_tasks.clear();
        self.background_agent_tasks.clear();
        self.finished_subagent_tasks.clear();
        self.active_workflows.clear();
        self.workflow_commands.clear();
        self.user_stopped_tasks.clear();
        self.early_ends.clear();
        self.report_watch = None;
        self.wake_lease = None;
        self.wake_trigger = None;
        for workflow in &mut self.finished_workflows {
            workflow.process_ended = true;
        }
    }

    fn workflow_of_call(&mut self, tool_use_id: &str) -> Option<&mut LiveWorkflow> {
        self.active_workflows
            .values_mut()
            .chain(self.finished_workflows.iter_mut())
            .find(|w| w.tool_use_id.as_deref() == Some(tool_use_id))
    }

    /// The run (live or ended) and member the host knows as `subagent_id`.
    pub(super) fn workflow_by_subagent(
        &self,
        subagent_id: &str,
    ) -> Option<(&LiveWorkflow, Option<AgentKey>)> {
        let mut runs = self
            .active_workflows
            .values()
            .chain(self.finished_workflows.iter().rev());
        runs.find_map(|w| {
            if w.subagent_id == subagent_id
                || w.tool_use_id.as_deref() == Some(subagent_id)
                || w.task_id == subagent_id
            {
                return Some((w, None));
            }
            w.member(subagent_id).map(|key| (w, Some(key.clone())))
        })
    }

    /// The id the host knows Claude's task `task_id` by.
    pub(super) fn shown_id(&self, task_id: &str) -> String {
        if let Some(tool_use_id) = self.tasks.get(task_id) {
            return tool_use_id.clone();
        }
        match self.workflow_by_subagent(task_id) {
            Some((workflow, None)) => workflow.subagent_id.clone(),
            _ => task_id.to_owned(),
        }
    }

    /// Claude's id of the task the host knows as `id`, or `id` when it is Claude's own.
    pub(super) fn claude_task_id(&self, id: &str) -> String {
        let known = match self.workflow_by_subagent(id) {
            Some((workflow, None)) => Some(workflow.task_id.clone()),
            Some((workflow, Some(key))) => {
                let agent = workflow.progress.agents.get(&key);
                agent.and_then(|agent| agent.agent_id.clone())
            }
            None => {
                let mut tasks = self.tasks.iter();
                tasks
                    .find(|(_, tool_use_id)| tool_use_id.as_str() == id)
                    .map(|(task_id, _)| task_id.clone())
            }
        };
        known.unwrap_or_else(|| id.to_owned())
    }

    /// Work ended that Claude may answer with a turn of its own.
    pub(super) fn note_wake_trigger(&mut self, trigger: goat2_contracts::ContinuationTrigger) {
        self.wake_trigger = Some((tokio::time::Instant::now() + WAKE_LEASE, trigger));
    }

    /// The work that turn answers, when it is known.
    pub(super) fn take_wake_trigger(
        &mut self,
    ) -> Option<Box<goat2_contracts::ContinuationTrigger>> {
        let (until, trigger) = self.wake_trigger.take()?;
        (tokio::time::Instant::now() < until).then(|| Box::new(trigger))
    }

    /// Claims a command started inside a workflow, so it is not counted as the chat's own. The
    /// claim ends with the command or with every run that may own it.
    pub(super) fn claim_workflow_command(&mut self, task_id: &str, task: &Value) -> bool {
        if self.workflow_commands.contains_key(task_id) {
            return true;
        }
        if task.get("owned_by_subagent").and_then(Value::as_bool) != Some(true) {
            return false;
        }
        let owners: BTreeSet<String> = match task.get("parent_task_id").and_then(Value::as_str) {
            Some(parent) if self.active_workflows.contains_key(parent) => {
                [parent.to_owned()].into()
            }
            Some(parent) => {
                let of_agent: BTreeSet<String> = self
                    .active_workflows
                    .values()
                    .filter(|w| w.owns_agent(parent))
                    .map(|w| w.task_id.clone())
                    .collect();
                // An ordinary subagent's command. An id Claude never announced is no parent.
                if of_agent.is_empty()
                    && (self.tasks.contains_key(parent)
                        || self.live_subagent_tasks.contains(parent)
                        || self.finished_subagent_tasks.contains(parent))
                {
                    return false;
                }
                if of_agent.is_empty() {
                    self.active_workflows.keys().cloned().collect()
                } else {
                    of_agent
                }
            }
            None => self.active_workflows.keys().cloned().collect(),
        };
        if owners.is_empty() {
            return false;
        }
        self.workflow_commands.insert(task_id.to_owned(), owners);
        true
    }

    /// A run ended: commands no live run may own any more are the chat's again.
    fn release_workflow_commands(&mut self, workflow: &str) {
        let mut released = Vec::new();
        self.workflow_commands.retain(|command, owners| {
            owners.remove(workflow);
            if owners.is_empty() {
                released.push(command.clone());
            }
            !owners.is_empty()
        });
        self.background_commands.extend(released);
    }
}

impl Inner {
    /// Task frames and rosters that concern a workflow. True when the frame was fully handled.
    pub(super) fn on_workflow_system(
        &self,
        state: &mut State,
        subtype: &str,
        message: &Value,
    ) -> bool {
        if subtype == "background_tasks_changed" {
            if let Some(tasks) = message.get("tasks").and_then(Value::as_array) {
                self.sync_workflow_roster(state, tasks);
            }
            return false;
        }
        if !matches!(
            subtype,
            "task_started" | "task_progress" | "task_updated" | "task_notification"
        ) {
            return false;
        }
        let Some(task_id) = protocol::str_field(message, "task_id") else {
            return false;
        };
        let opens = (subtype == "task_started" && is_workflow_task(message))
            // Only a workflow reports members, so this frame shows a run whose start was missed.
            || (subtype == "task_progress"
                && message
                    .get("workflow_progress")
                    .and_then(Value::as_array)
                    .is_some_and(|entries| !entries.is_empty()));
        let mut frame = message.clone();
        if let Some(workflow) = state.active_workflows.get_mut(&task_id) {
            workflow.drop_repeated_members(&mut frame);
        }
        let frame = self.scrub_workflow_frame(frame);
        let message = &frame;
        if opens && self.open_workflow(state, &task_id, message) {
            // Its end came first.
            self.replay_early_end(state, &task_id, message);
            if !state.active_workflows.contains_key(&task_id) {
                return true;
            }
        }
        if let Some(mut workflow) = state.active_workflows.remove(&task_id) {
            if workflow.is_late(message) {
                state.active_workflows.insert(task_id, workflow);
                return true;
            }
            workflow.note(message);
            workflow.parent_id = (workflow.parent_task_id.as_deref()).map(|id| state.shown_id(id));
            workflow.report_due = None;
            match Self::reduce_workflow_frame(&mut workflow, &state.session_id, subtype, message) {
                Some(end) => {
                    self.finish_workflow(state, workflow, end, subtype == "task_notification")
                }
                None => {
                    self.publish_workflow(&mut workflow);
                    state.active_workflows.insert(task_id, workflow);
                }
            }
            return true;
        }
        if let Some(at) = state
            .finished_workflows
            .iter()
            .position(|w| w.task_id == task_id)
        {
            self.on_ended_workflow_frame(state, at, subtype, message);
            return true;
        }
        if message.get("task_type").and_then(Value::as_str) == Some("local_bash")
            || state.workflow_commands.contains_key(&task_id)
        {
            return false;
        }
        if self.on_workflow_agent_task(state, &task_id, subtype, message) {
            return true;
        }
        state.keep_early_end(&task_id, subtype, message);
        false
    }

    /// Applies the end that arrived before anything showed this task to be a workflow, unless
    /// `opening` starts a newer run of it.
    fn replay_early_end(&self, state: &mut State, task_id: &str, opening: &Value) {
        let Some(at) = state.early_ends.iter().position(|(id, _)| id == task_id) else {
            return;
        };
        let Some((_, end)) = state.early_ends.remove(at) else {
            return;
        };
        let run = |frame: &Value| protocol::str_field(frame, "run_id");
        if matches!((run(opening), run(&end)), (Some(new), Some(old)) if new > old) {
            return;
        }
        if let Some(workflow) = state.active_workflows.get_mut(task_id) {
            workflow.note(opening);
        }
        let subtype = protocol::str_field(&end, "subtype").unwrap_or_default();
        self.on_workflow_system(state, &subtype, &end);
    }

    /// True when the task is a run not followed until now.
    fn open_workflow(&self, state: &mut State, task_id: &str, message: &Value) -> bool {
        if let Some(at) = state
            .finished_workflows
            .iter()
            .position(|w| w.task_id == task_id)
        {
            if !state.finished_workflows[at].reopened_by(message) {
                return false;
            }
            state.finished_workflows.remove(at);
        }
        let opened = !state.active_workflows.contains_key(task_id);
        let turn_id = state.turn.as_ref().map(|turn| turn.id.clone());
        let workflow = state
            .active_workflows
            .entry(task_id.to_owned())
            .or_insert_with(|| {
                LiveWorkflow::new(
                    task_id.to_owned(),
                    protocol::str_field(message, "tool_use_id"),
                )
            });
        if workflow.turn_id.is_none() {
            workflow.turn_id = turn_id;
        }
        opened
    }

    /// Applies one frame of the run itself; Some when it ended the run.
    fn reduce_workflow_frame(
        workflow: &mut LiveWorkflow,
        session_id: &str,
        subtype: &str,
        message: &Value,
    ) -> Option<WorkflowEnd> {
        match subtype {
            "task_progress" => {
                workflow.paused = false;
                workflow.progress.apply_frame(message);
                None
            }
            "task_updated" => {
                let patch = message.get("patch")?;
                let status = patch.get("status").and_then(Value::as_str);
                if status.is_some() {
                    workflow.paused = status == Some("paused");
                }
                terminal_status(status).map(|status| WorkflowEnd {
                    status,
                    reason: protocol::str_field(patch, "error"),
                    summary: None,
                })
            }
            "task_notification" => {
                workflow.progress.apply_usage(message);
                workflow.output_file = protocol::str_field(message, "output_file")
                    .and_then(|file| run_output_file(&file, session_id, &workflow.task_id));
                let status = message.get("status").and_then(Value::as_str);
                Some(WorkflowEnd {
                    status: terminal_status(status).unwrap_or(TurnItemStatus::Cancelled),
                    reason: protocol::str_field(message, "reason"),
                    summary: protocol::str_field(message, "summary"),
                })
            }
            _ => None,
        }
    }

    /// The closing notification that follows a terminal update names the summary and output file.
    fn on_ended_workflow_frame(
        &self,
        state: &mut State,
        at: usize,
        subtype: &str,
        message: &Value,
    ) {
        if subtype != "task_notification" || state.finished_workflows[at].is_late(message) {
            return;
        }
        let Some(mut workflow) = state.finished_workflows.remove(at) else {
            return;
        };
        if let Some(late) =
            Self::reduce_workflow_frame(&mut workflow, &state.session_id, subtype, message)
            && let Some(end) = workflow.end.as_mut()
            && end.summary.is_none()
        {
            end.summary = late.summary;
        }
        self.complete_workflow_item(state, &mut workflow);
        state.finished_workflows.insert(at, workflow);
    }

    /// A `task_*` frame of an agent that runs inside a workflow: it belongs to the run, never to the
    /// chat's own subagents.
    fn on_workflow_agent_task(
        &self,
        state: &mut State,
        task_id: &str,
        subtype: &str,
        message: &Value,
    ) -> bool {
        let parent = message.get("parent_task_id").and_then(Value::as_str);
        let call = message.get("tool_use_id").and_then(Value::as_str);
        let owns = |w: &LiveWorkflow| {
            parent == Some(w.task_id.as_str())
                || (call.is_some() && w.tool_use_id.as_deref() == call)
                || w.owns_agent(task_id)
                || parent.is_some_and(|parent| w.owns_agent(parent))
        };
        if let Some(workflow) = state.active_workflows.values_mut().find(|w| owns(w)) {
            workflow
                .progress
                .apply_agent_task(task_id, subtype, message);
            self.publish_workflow(workflow);
            return true;
        }
        state.finished_workflows.iter().any(owns)
    }

    /// `background_tasks_changed` names every live task. A run it named before and names no longer
    /// is gone, also when its closing frames were lost.
    fn sync_workflow_roster(&self, state: &mut State, tasks: &[Value]) {
        let mut live = BTreeSet::new();
        for task in tasks {
            let Some(id) = protocol::str_field(task, "task_id").filter(|id| !id.is_empty()) else {
                continue;
            };
            if is_workflow_task(task) && self.open_workflow(state, &id, task) {
                self.replay_early_end(state, &id, task);
            }
            if let Some(workflow) = state.active_workflows.get_mut(&id) {
                workflow.note(&self.scrub_workflow_frame(task.clone()));
                workflow.seen_in_roster = true;
            }
            live.insert(id);
        }
        let due = tokio::time::Instant::now() + REPORT_GRACE;
        for (id, workflow) in &mut state.active_workflows {
            if live.contains(id) {
                workflow.report_due = None;
            } else if workflow.seen_in_roster {
                workflow.report_due.get_or_insert(due);
            }
        }
    }

    /// Ends every run whose closing report is overdue, and closes the row of one that ended without
    /// its closing words.
    pub(super) fn settle_overdue_workflows(&self, state: &mut State) {
        let now = tokio::time::Instant::now();
        let overdue = |w: &LiveWorkflow| w.report_due.is_some_and(|due| due <= now);
        let gone: Vec<String> = state
            .active_workflows
            .iter()
            .filter(|(_, w)| overdue(w))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some(workflow) = state.active_workflows.remove(&id) {
                let reason = if workflow.paused {
                    "Claude paused the workflow"
                } else {
                    "Claude no longer runs the workflow and did not report how it ended"
                };
                let end = WorkflowEnd {
                    status: TurnItemStatus::Interrupted,
                    reason: Some(reason.to_owned()),
                    summary: None,
                };
                self.finish_workflow(state, workflow, end, true);
            }
        }
        self.complete_ended_workflow_items(state, overdue);
    }

    /// Wakes the session when the next closing report is overdue, as Claude may send nothing more.
    pub(super) fn watch_workflow_reports(self: &Arc<Self>, state: &mut State) {
        let next = state
            .active_workflows
            .values()
            .chain(state.finished_workflows.iter().filter(|w| w.call.is_some()))
            .filter_map(|w| w.report_due)
            .min();
        let Some(due) = next else {
            state.report_watch = None;
            return;
        };
        // One that is already set for this time or earlier looks again when it fires.
        if state.report_watch.is_some_and(|set| set <= due) {
            return;
        }
        state.report_watch = Some(due);
        let session = Arc::downgrade(self);
        let generation = self.generation.load(Ordering::SeqCst);
        tokio::spawn(async move {
            tokio::time::sleep_until(due).await;
            let Some(inner) = session.upgrade() else {
                return;
            };
            let _gate = inner.frame_gate.lock();
            let Ok(mut state) = inner.state.lock() else {
                return;
            };
            if generation != inner.generation.load(Ordering::SeqCst) || state.exited {
                return;
            }
            state.report_watch = None;
            inner.settle_overdue_workflows(&mut state);
            inner.watch_workflow_reports(&mut state);
        });
    }

    fn complete_ended_workflow_items(
        &self,
        state: &mut State,
        which: impl Fn(&LiveWorkflow) -> bool,
    ) {
        for at in 0..state.finished_workflows.len() {
            if state.finished_workflows[at].call.is_none() || !which(&state.finished_workflows[at])
            {
                continue;
            }
            if let Some(mut workflow) = state.finished_workflows.remove(at) {
                self.complete_workflow_item(state, &mut workflow);
                state.finished_workflows.insert(at, workflow);
            }
        }
    }

    /// The one end of a run. `reported`: no closing notification is still to come.
    fn finish_workflow(
        &self,
        state: &mut State,
        mut workflow: LiveWorkflow,
        mut end: WorkflowEnd,
        reported: bool,
    ) {
        let asked = state.user_stopped_tasks.remove(&workflow.task_id);
        // A run that completed before the stop reached it was not stopped.
        workflow.stopped_by_user = asked && end.status != TurnItemStatus::Completed;
        if workflow.stopped_by_user && end.status == TurnItemStatus::Failed {
            end.status = TurnItemStatus::Cancelled;
        }
        let (running, queued) = match end.status {
            TurnItemStatus::Completed => {
                (WorkflowAgentState::Completed, WorkflowAgentState::Stopped)
            }
            TurnItemStatus::Cancelled => (WorkflowAgentState::Stopped, WorkflowAgentState::Stopped),
            _ => (
                WorkflowAgentState::Interrupted,
                WorkflowAgentState::Interrupted,
            ),
        };
        workflow.progress.settle(running, queued);
        // Claude answers a run that ended by itself with a turn of its own.
        let answered = matches!(
            end.status,
            TurnItemStatus::Completed | TurnItemStatus::Failed
        );
        workflow.end = Some(end);
        if answered {
            state.wake_lease = Some(tokio::time::Instant::now() + WAKE_LEASE);
            state.note_wake_trigger(workflow.wake_trigger());
        }
        state.release_workflow_commands(&workflow.task_id);
        self.publish_workflow(&mut workflow);
        if reported {
            workflow.report_due = None;
            self.complete_workflow_item(state, &mut workflow);
        } else {
            workflow.report_due = Some(tokio::time::Instant::now() + REPORT_GRACE);
        }
        if state.finished_workflows.len() >= MAX_FINISHED_WORKFLOWS
            && let Some(mut oldest) = state.finished_workflows.pop_front()
        {
            self.complete_workflow_item(state, &mut oldest);
        }
        state.finished_workflows.push_back(workflow);
    }

    /// A new process takes over: the runs of the old one end, and its requests close, as an answer
    /// would reach a process that never asked.
    pub(super) fn settle_replaced(&self, state: &mut State) {
        self.interrupt_workflows(state, false, REPLACED);
        state.session_requests.clear();
        for (key, _) in state.pending.drain() {
            self.emit(EngineEvent::RequestClosed { key });
        }
    }

    /// The Claude process is gone: every run ends as interrupted. What it takes to resume one (run
    /// id, script) stays readable through [ClaudeSession::workflows].
    pub(super) fn interrupt_workflows(&self, state: &mut State, stopping: bool, reason: &str) {
        for (_, workflow) in std::mem::take(&mut state.active_workflows) {
            let end = WorkflowEnd {
                status: TurnItemStatus::Interrupted,
                reason: Some(if stopping {
                    "The Claude session was stopped".to_owned()
                } else {
                    format!("{SESSION_RESTARTED}: {}", self.redact_secrets(reason))
                }),
                summary: None,
            };
            self.finish_workflow(state, workflow, end, true);
        }
        self.complete_ended_workflow_items(state, |_| true);
    }

    /// The result of a call that launched (or belongs to) a run: the call's item stays open until
    /// the run ends. Gives the call back when it launched none.
    pub(super) fn bind_workflow_launch(
        &self,
        state: &mut State,
        turn_id: &str,
        tool_id: &str,
        call: ToolCall,
        structured: Option<&Value>,
    ) -> Result<(), Box<ToolCall>> {
        let structured = structured.map(|result| self.scrub_workflow_frame(result.clone()));
        let launch = parse_launch(&call.name, structured.as_ref());
        let known = state.workflow_of_call(tool_id).is_some();
        let task_id = launch.as_ref().and_then(|l| l.task_id.clone());
        if !known {
            let Some(task_id) = task_id else {
                return Err(Box::new(call));
            };
            let ended = state
                .finished_workflows
                .iter()
                .any(|w| w.task_id == task_id);
            if !ended {
                state
                    .active_workflows
                    .entry(task_id.clone())
                    .or_insert_with(|| LiveWorkflow::new(task_id.clone(), None));
            }
            let mut runs = state
                .active_workflows
                .values_mut()
                .chain(state.finished_workflows.iter_mut());
            if let Some(workflow) = runs.find(|w| w.task_id == task_id) {
                workflow.bind_tool(tool_id.to_owned());
            }
            if !ended {
                self.replay_early_end(state, &task_id, &Value::Null);
            }
        }
        let Some(workflow) = state.workflow_of_call(tool_id) else {
            return Err(Box::new(call));
        };
        if let Some(launch) = launch {
            let old = std::mem::take(&mut workflow.launch);
            workflow.launch = WorkflowLaunch {
                task_id: launch.task_id.or(old.task_id),
                run_id: launch.run_id.or(old.run_id),
                name: launch.name.or(old.name),
                transcript_dir: launch.transcript_dir.or(old.transcript_dir),
                script_path: launch.script_path.or(old.script_path),
            };
        }
        workflow.turn_id = Some(turn_id.to_owned());
        workflow.call = Some(call);
        let task_id = workflow.task_id.clone();
        match state.active_workflows.get_mut(&task_id) {
            Some(workflow) => self.publish_workflow(workflow),
            // It ended before its launch was answered.
            None => self.complete_ended_workflow_items(state, |w| w.task_id == task_id),
        }
        Ok(())
    }

    /// The turn ends with this call unanswered: a live run keeps its open item.
    pub(super) fn keep_workflow_call(
        &self,
        state: &mut State,
        turn_id: &str,
        tool_id: &str,
        call: &ToolCall,
    ) -> bool {
        let Some(workflow) = state
            .active_workflows
            .values_mut()
            .find(|w| w.tool_use_id.as_deref() == Some(tool_id))
        else {
            return false;
        };
        workflow.turn_id = Some(turn_id.to_owned());
        workflow.call = Some(call.clone());
        true
    }

    /// Records that the user stops the task the host knows as `id`, before Claude hears of it, so
    /// frames that cross the request are read right. Gives Claude's id of the task.
    pub(super) fn note_user_stop(&self, id: &str) -> Result<String, EngineError> {
        let Ok(mut state) = self.state.lock() else {
            return Err(EngineError::Transport("state poisoned".into()));
        };
        let task_id = match state.workflow_by_subagent(id) {
            Some((workflow, _)) if workflow.end.is_some() => {
                return Err(EngineError::Unavailable(
                    "the workflow already ended".into(),
                ));
            }
            Some((workflow, None)) => workflow.task_id.clone(),
            Some((workflow, Some(key))) => {
                let agent = workflow.progress.agents.get(&key);
                match agent.and_then(|agent| agent.agent_id.clone()) {
                    Some(agent) if workflow.progress.has_own_task(&agent) => agent,
                    _ => {
                        return Err(EngineError::Unsupported(
                            "Claude cannot stop one agent of a workflow. Stop the workflow instead."
                                .into(),
                        ));
                    }
                }
            }
            None => state.claude_task_id(id),
        };
        state.user_stopped_tasks.insert(task_id.clone());
        if let Some(workflow) = state.active_workflows.get_mut(&task_id) {
            workflow.progress.note_user_stop();
        }
        Ok(task_id)
    }

    /// Claude refused the stop.
    pub(super) fn forget_user_stop(&self, task_id: &str) {
        if let Ok(mut state) = self.state.lock() {
            state.user_stopped_tasks.remove(task_id);
            if let Some(workflow) = state.active_workflows.get_mut(task_id) {
                workflow.progress.forget_user_stop();
            }
        }
    }
}
