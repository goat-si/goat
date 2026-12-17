//! Explicit `usage_update` step-boundary finite state machine for ACP turns.
//!
//! ACP agents such as Antigravity emit `sessionUpdate: "usage_update"` at the end of every model
//! step and carry no `phase` on their assistant message chunks. This module tracks the active
//! step explicitly so:
//! - steers written mid-step (or while a pre-steer tool is still executing) wait for that step to
//!   end before any reply or tool step counts as reading them (`STEER-01`);
//! - tool-only post-steer steps settle `steer_read` only once **every** root non-schedule tool
//!   started in that post-steer step completes cleanly (zero failed, zero running, zero pending
//!   permissions, zero unresolved declines);
//! - agents whose `usage_update` is purely a mid-stream usage report (`usage_update_ends_steps ==
//!   false`) experience zero step-boundary transitions.

use std::collections::{HashMap, HashSet};

/// Explicit FSM state of the agent's current model step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum StepBoundary {
    /// Between model steps: a step-ending `usage_update` arrived and no new prompt dispatch or
    /// model output has started yet.
    #[default]
    BetweenSteps,
    /// A prompt or steer was dispatched, or model output is in progress in the current step, and
    /// no terminating `usage_update` has arrived for it yet.
    InStep(StepActivity),
}

/// Output observed inside the current model step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct StepActivity {
    pub saw_text: bool,
    pub saw_thought: bool,
    pub saw_tool: bool,
    /// Root non-schedule tools newly started in THIS step (never pre-existing tools updated later).
    pub started_tool_ids: HashSet<String>,
    /// Subset of `started_tool_ids` that reached `status == "completed"`.
    pub completed_tool_ids: HashSet<String>,
    /// Subset of `started_tool_ids` that reached `status == "failed"` or `"cancelled"`.
    pub failed_tool_ids: HashSet<String>,
}

/// A tool-only step whose `usage_update` arrived while one or more of its newly started root
/// non-schedule tools were still executing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AwaitingToolStep {
    step_index: u64,
    remaining_tool_ids: HashSet<String>,
    saw_completed: bool,
    saw_failed: bool,
}

const MAX_AWAITING_TOOL_STEPS: usize = 32;

/// What a turn knows of the agent's model steps around its steers.
#[derive(Debug, Default)]
pub(super) struct SteerSteps {
    /// The flavor reports the end of every model step with `usage_update`
    /// ([crate::flavor::AcpFlavor::reply_ends_with_usage_update]); without it a `usage_update`
    /// ends nothing.
    pub usage_update_ends_steps: bool,
    /// The host owns queued follow-ups. Explain a background hold at most once per turn.
    pub followup_notice_sent: bool,
    /// A steer of this turn was written to the agent.
    pub steer_sent: bool,
    /// Monotonic index of the current model step (incremented on every step-ending `usage_update`).
    pub step_index: u64,
    /// Current step FSM state.
    pub boundary: StepBoundary,
    /// Root non-schedule tool ids already seen in this turn so updates for pre-steer tools never
    /// register as newly started in a later step.
    known_root_tools: HashSet<String>,
    /// Tool-only post-steer steps waiting for all their parallel tools to reach terminal status.
    awaiting_tool_steps: Vec<AwaitingToolStep>,
    /// The projector's `assistant_text_seq` when each prompt's `session/prompt` answer was read
    /// off the wire, so a superseded prompt settling later never closes text that came after it.
    pub answered_at_text_seq: HashMap<u64, u64>,
}

impl SteerSteps {
    pub(super) fn for_flavor(flavor: &dyn crate::flavor::AcpFlavor) -> Self {
        Self {
            usage_update_ends_steps: flavor.reply_ends_with_usage_update(),
            // The turn's first prompt is dispatched as the turn starts: inference is under way.
            boundary: StepBoundary::InStep(StepActivity::default()),
            ..Self::default()
        }
    }

    pub(super) fn is_step_open(&self) -> bool {
        matches!(self.boundary, StepBoundary::InStep(_))
    }

    fn with_in_step(&mut self, f: impl FnOnce(&mut StepActivity)) {
        if matches!(self.boundary, StepBoundary::BetweenSteps) {
            self.boundary = StepBoundary::InStep(StepActivity::default());
        }
        if let StepBoundary::InStep(activity) = &mut self.boundary {
            f(activity);
        }
    }

    /// Record a steer being written to the agent.
    ///
    /// Returns `(sent_at_step, needs_step_end)`: a steer written while an LLM step is currently
    /// open must wait for a `usage_update` step boundary before subsequent output or tool
    /// completions count as reading it (`STEER-01`). Pre-steer tools executing while `BetweenSteps`
    /// are already tracked in `known_root_tools` and earlier `AwaitingToolStep`s, so they never
    /// falsely satisfy the new steer while the next inference step (`step_index`) remains eligible.
    pub(super) fn on_steer_sent(&mut self) -> (u64, bool) {
        let needs_step_end = self.usage_update_ends_steps && self.is_step_open();
        let sent_at_step = self.step_index;
        self.steer_sent = true;
        self.with_in_step(|_| {});
        (sent_at_step, needs_step_end)
    }

    /// Record a root subagent (`ToolRoute::Handled`) or schedule tool start so `StepBoundary`
    /// reopens to `InStep` without adding the tool to `started_tool_ids` (it cannot satisfy
    /// tool-only `steer_read`, yet a steer arriving before trailing text in the same step waits
    /// for `usage_update`).
    pub(super) fn on_non_completing_root_tool(
        &mut self,
        is_start: bool,
        tool_call_id: Option<&str>,
    ) {
        let is_new = tool_call_id.is_some_and(|id| self.known_root_tools.insert(id.to_owned()));
        if is_start || is_new {
            self.on_root_output(false, false, true);
        }
    }

    /// Record non-tool root output (`agent_message*` or `agent_thought*`).
    pub(super) fn on_root_output(&mut self, saw_text: bool, saw_thought: bool, saw_tool: bool) {
        if !saw_text && !saw_thought && !saw_tool {
            return;
        }
        self.with_in_step(|act| {
            act.saw_text |= saw_text;
            act.saw_thought |= saw_thought;
            act.saw_tool |= saw_tool;
        });
    }

    /// Record a projected root non-schedule tool update.
    ///
    /// Returns `Some(step_index)` when a previously `usage_update`-ended tool-only step's final
    /// awaiting tool just finished cleanly (`completed`, zero failures in that step).
    pub(super) fn on_root_tool_update(
        &mut self,
        tool_call_id: &str,
        status: Option<&str>,
    ) -> Option<u64> {
        let is_new = self.known_root_tools.insert(tool_call_id.to_owned());
        let is_completed = status == Some("completed");
        let is_failed = matches!(status, Some("failed" | "cancelled"));

        if is_new {
            self.with_in_step(|act| {
                act.saw_tool = true;
                act.started_tool_ids.insert(tool_call_id.to_owned());
                if is_completed {
                    act.completed_tool_ids.insert(tool_call_id.to_owned());
                } else if is_failed {
                    act.failed_tool_ids.insert(tool_call_id.to_owned());
                }
            });
            return None;
        }

        // Update current step activity ONLY if this tool was started in the current step.
        if let StepBoundary::InStep(act) = &mut self.boundary
            && act.started_tool_ids.contains(tool_call_id)
        {
            if is_completed {
                act.completed_tool_ids.insert(tool_call_id.to_owned());
            } else if is_failed {
                act.failed_tool_ids.insert(tool_call_id.to_owned());
            }
        }

        // Check whether this terminal update finishes an awaiting post-usage_update tool-only step.
        if !self.usage_update_ends_steps || (!is_completed && !is_failed) {
            return None;
        }
        let mut completed_step_index: Option<u64> = None;
        self.awaiting_tool_steps.retain_mut(|batch| {
            if batch.remaining_tool_ids.remove(tool_call_id) {
                if is_completed {
                    batch.saw_completed = true;
                } else if is_failed {
                    batch.saw_failed = true;
                }
            }
            if batch.remaining_tool_ids.is_empty() {
                if batch.saw_completed && !batch.saw_failed {
                    completed_step_index = Some(
                        completed_step_index
                            .map_or(batch.step_index, |prev| prev.max(batch.step_index)),
                    );
                }
                false
            } else {
                true
            }
        });
        completed_step_index
    }

    /// Advance the FSM on a root `usage_update`.
    ///
    /// Returns `Some(ended_step_index)` when this `usage_update` ended a tool-only step whose
    /// newly started root non-schedule tools ALL already finished with `completed` (zero failures).
    /// When some newly started tools are still executing, queues an `AwaitingToolStep` so
    /// completion is checked once every parallel tool finishes.
    pub(super) fn on_usage_update(&mut self) -> Option<u64> {
        if !self.usage_update_ends_steps {
            return None;
        }
        let ended_step_index = self.step_index;
        let ended_activity = match std::mem::replace(&mut self.boundary, StepBoundary::BetweenSteps)
        {
            StepBoundary::InStep(act) => act,
            StepBoundary::BetweenSteps => StepActivity::default(),
        };
        self.step_index = self.step_index.saturating_add(1);

        if ended_activity.saw_text || ended_activity.started_tool_ids.is_empty() {
            return None;
        }
        if !ended_activity.failed_tool_ids.is_empty() {
            return None;
        }

        let remaining: HashSet<String> = ended_activity
            .started_tool_ids
            .iter()
            .filter(|id| !ended_activity.completed_tool_ids.contains(*id))
            .cloned()
            .collect();

        if remaining.is_empty() {
            if !ended_activity.completed_tool_ids.is_empty() {
                return Some(ended_step_index);
            }
            return None;
        }

        if self.awaiting_tool_steps.len() >= MAX_AWAITING_TOOL_STEPS {
            self.awaiting_tool_steps.remove(0);
        }
        self.awaiting_tool_steps.push(AwaitingToolStep {
            step_index: ended_step_index,
            remaining_tool_ids: remaining,
            saw_completed: !ended_activity.completed_tool_ids.is_empty(),
            saw_failed: false,
        });
        None
    }
}
