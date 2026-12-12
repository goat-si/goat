use goat2_engine_api::EngineEvent;

use super::{TurnProjector, put_tool_output, running_status};
use crate::flavor::{AcpFlavor, BackgroundMutation, BackgroundStatus};
use crate::items::{ToolState, tool_output_text};

impl TurnProjector {
    /// v1 `hydratedRegisteredMonitor` (adapter.ts:2558-2621): the tool call reports on a background
    /// task this turn registered. Such a poll resembles subagent hydration and is not one.
    pub fn reports_on_registered_background_task(
        &self,
        flavor: &dyn AcpFlavor,
        tool: &ToolState,
    ) -> bool {
        let own = flavor.background_task_id(tool);
        flavor.background_task_completions(tool).iter().any(|c| {
            own.as_deref() == Some(c.task_id.as_str())
                || self
                    .background_tasks
                    .iter()
                    .any(|(task, _)| *task == c.task_id)
        })
    }

    fn background_tool_index(&self, task_id: &str) -> Option<usize> {
        let tool_id = self
            .background_tasks
            .iter()
            .find(|(task, _)| task == task_id)
            .map(|(_, tool)| tool.clone())?;
        self.tools.iter().position(|t| t.tool_call_id == tool_id)
    }

    /// After a tool call merged: plan files, background tasks, then the tool itself (v1 `emitTool`,
    /// adapter.ts:2474-2642, with the plan capture of adapter.ts:3257-3264). Subagent tool calls
    /// never reach the projector: [crate::subagents::SubagentTracker] takes them first.
    pub(super) fn after_tool_update(&mut self, tool_call_id: &str, out: &mut Vec<EngineEvent>) {
        let Some(index) = self
            .tools
            .iter()
            .position(|t| t.tool_call_id == tool_call_id)
        else {
            return;
        };
        let tool = self.tools[index].clone();
        let Some(hooks) = self
            .hooks
            .clone()
            .filter(|_| !tool.is_screen && !tool.is_unresolved_goat_call && !tool.is_code_run)
        else {
            if tool.is_terminal() {
                self.write_tool(index, None, out);
            } else {
                self.start_tool(index, out);
            }
            return;
        };
        let flavor = &hooks.0;
        if let Some(markdown) = flavor.proposed_plan_markdown(&tool, &self.launch_env)
            && !markdown.is_empty()
        {
            self.proposed_plan(markdown, out);
        }
        if let Some(task_id) = flavor.background_task_id(&tool) {
            if !self
                .background_tasks
                .iter()
                .any(|(task, _)| *task == task_id)
            {
                self.background_tasks
                    .push((task_id.clone(), tool.tool_call_id.clone()));
            }
            if flavor.is_persistent_background_tool(&tool) {
                self.persistent_tasks.insert(task_id);
            }
        }
        for completion in flavor.background_task_completions(&tool) {
            if completion.status != BackgroundStatus::Running {
                self.awaiting_hydration.remove(&completion.task_id);
            }
            if let Some(target) = self.background_tool_index(&completion.task_id)
                && self.tools[target].tool_call_id != tool.tool_call_id
            {
                self.hydrate_background_tool(target, &completion, out);
            }
        }
        if tool.is_terminal() {
            self.write_tool(index, None, out);
        } else {
            self.start_tool(index, out);
        }
    }

    /// v1 adapter.ts:2581-2615: a poll or kill reports on a registered background tool.
    fn hydrate_background_tool(
        &mut self,
        index: usize,
        completion: &BackgroundMutation,
        out: &mut Vec<EngineEvent>,
    ) {
        let tool = &mut self.tools[index];
        tool.status = Some(
            match completion.status {
                BackgroundStatus::Running => "in_progress",
                BackgroundStatus::Failed => "failed",
                BackgroundStatus::Completed => "completed",
            }
            .into(),
        );
        if !completion.append_output.is_empty() {
            let empty = tool_output_text(tool).is_none();
            put_tool_output(tool, &completion.append_output, !empty);
        }
        if completion.status != BackgroundStatus::Running {
            self.ended_tasks.insert(completion.task_id.clone());
            self.write_tool(index, None, out);
        }
    }

    /// v1 adapter.ts:4047-4111.
    pub(super) fn injected_user_text(&mut self, text: &str) {
        let Some(hooks) = self.hooks.clone() else {
            return;
        };
        for mutation in hooks.0.background_tool_mutations(text) {
            let Some(index) = self.background_tool_index(&mutation.task_id) else {
                continue;
            };
            // An ended monitor stays open until its output is hydrated or the task ends.
            if mutation.status != BackgroundStatus::Running {
                self.awaiting_hydration.insert(mutation.task_id.clone());
            }
            let tool = &mut self.tools[index];
            tool.status = Some("in_progress".into());
            put_tool_output(tool, &mutation.append_output, true);
        }
    }

    /// A structured background task start or end (v1 `applyBackgroundTaskMutation` and
    /// `finishRegisteredBackgroundTool`, adapter.ts:3187-3213,5480-5530).
    pub fn background_task(
        &mut self,
        task_id: &str,
        status: BackgroundStatus,
        output: Option<&str>,
        out: &mut Vec<EngineEvent>,
    ) {
        if status == BackgroundStatus::Running {
            self.ended_tasks.remove(task_id);
            return;
        }
        self.ended_tasks.insert(task_id.to_owned());
        self.awaiting_hydration.remove(task_id);
        let Some(index) = self.background_tool_index(task_id) else {
            return;
        };
        if !running_status(self.tools[index].status.as_deref()) {
            return;
        }
        let tool = &mut self.tools[index];
        tool.status = Some(
            if status == BackgroundStatus::Failed {
                "failed"
            } else {
                "completed"
            }
            .into(),
        );
        if let Some(output) = output {
            put_tool_output(tool, output, false);
        }
        self.write_tool(index, None, out);
    }

    /// End every registered background task that has not ended with `status`:
    /// used when the background command hold expires (`Completed`) or when the runtime exits
    /// (`Failed`).
    pub fn end_background_tasks_with(
        &mut self,
        status: BackgroundStatus,
        out: &mut Vec<EngineEvent>,
    ) {
        let tasks: Vec<String> = self
            .background_tasks
            .iter()
            .map(|(task, _)| task.clone())
            .filter(|task| !self.ended_tasks.contains(task))
            .collect();
        for task in tasks {
            self.background_task(&task, status, None, out);
        }
        self.awaiting_hydration.clear();
    }

    /// End every registered background task that has not ended (its tool closes as completed):
    /// nothing will report them any more (the Antigravity background command hold expired).
    pub fn end_background_tasks(&mut self, out: &mut Vec<EngineEvent>) {
        self.end_background_tasks_with(BackgroundStatus::Completed, out);
    }

    /// Registered background tasks that have not ended: their commands may still run.
    pub fn unended_background_tasks(&self) -> Vec<String> {
        self.background_tasks
            .iter()
            .map(|(task, _)| task)
            .filter(|task| !self.ended_tasks.contains(*task))
            .cloned()
            .collect()
    }

    /// Clear deferred background tracking state without altering already-emitted items (used on
    /// settled-turn Stop before `finish(TurnItemStatus::Interrupted)`).
    pub fn clear_background_tracking(&mut self) {
        self.awaiting_hydration.clear();
        self.background_tasks.clear();
        self.persistent_tasks.clear();
    }

    /// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43) for flavors without
    /// `toolOutlivesPrompt` / `wakeOnDetachedRequest`: hydration still owed or a non-persistent
    /// background task still running. Running subagents are the tracker's
    /// ([crate::subagents::SubagentTracker::blocks_turn]); the driver asks both.
    pub fn has_deferred_background_work(&self) -> bool {
        if !self.awaiting_hydration.is_empty() {
            return true;
        }
        for (task_id, tool_id) in &self.background_tasks {
            if self.persistent_tasks.contains(task_id) || self.ended_tasks.contains(task_id) {
                continue;
            }
            if self
                .tool(tool_id)
                .is_some_and(|tool| running_status(tool.status.as_deref()))
            {
                return true;
            }
        }
        false
    }
}
