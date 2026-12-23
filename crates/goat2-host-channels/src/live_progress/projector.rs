//! Turns a thread's live events into what a channel may show: a phase and a plan. Pure. Commands, paths,
//! arguments, output and reasoning text are read only to pick a [Phase] and never leave this file.

use goat2_contracts::{
    CommandAction, ContentStreamKind, ItemId, LogEvent, NotifyKind, PlanStepStatus, RequestId,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host_api::ThreadLive;

/// Running items one conversation tracks; older ones are forgotten first.
const MAX_RUNNING: usize = 256;

/// What the bot is doing now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Working,
    Thinking,
    Reading,
    Searching,
    Testing,
    Command,
    Editing,
    Web,
    Screen,
    Helpers,
    Tool,
    Tidying,
    Writing,
    Waiting,
    /// [Phase::Waiting] where the request's card is in the chat itself.
    WaitingHere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepState {
    Pending,
    Running,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) text: String,
    pub(crate) state: StepState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TurnView {
    pub(crate) phase: Phase,
    pub(crate) plan: Vec<Step>,
}

/// What the driver must do about an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal {
    None,
    /// The view may have changed.
    View,
    /// A run started or ended: ask the host whether the thread is still busy.
    RunEdge,
    /// The person's answer is on the thread log at this position.
    Answer(u64),
}

#[derive(Debug, Default)]
pub(crate) struct Projector {
    running: Vec<(ItemId, Phase)>,
    writing: Option<ItemId>,
    thinking: Option<ItemId>,
    open: Vec<RequestId>,
    plan: Vec<Step>,
}

impl Projector {
    pub(crate) fn view(&self) -> TurnView {
        let phase = if !self.open.is_empty() {
            Phase::Waiting
        } else if let Some((_, phase)) = self.running.last() {
            *phase
        } else if self.writing.is_some() {
            Phase::Writing
        } else if self.thinking.is_some() {
            Phase::Thinking
        } else {
            Phase::Working
        };
        TurnView {
            phase,
            plan: self.plan.clone(),
        }
    }

    /// Events were lost: what was running is unknown now. Open requests and the plan stay.
    pub(crate) fn resync(&mut self) {
        self.running.clear();
        self.writing = None;
        self.thinking = None;
    }

    pub(crate) fn apply(&mut self, event: &ThreadLive) -> Signal {
        match event {
            ThreadLive::Line(line) => self.line(line.seq, &line.event),
            ThreadLive::ItemStarted(item) => {
                if matches!(
                    item.status,
                    TurnItemStatus::Completed
                        | TurnItemStatus::Failed
                        | TurnItemStatus::Cancelled
                        | TurnItemStatus::Interrupted
                ) {
                    self.ended(&item.id);
                } else {
                    self.started(item);
                }
                Signal::View
            }
            ThreadLive::Text {
                item_id,
                stream_kind,
                ..
            } => {
                let slot = match stream_kind {
                    ContentStreamKind::AssistantText => &mut self.writing,
                    ContentStreamKind::ReasoningText | ContentStreamKind::ReasoningSummaryText => {
                        &mut self.thinking
                    }
                    _ => return Signal::None,
                };
                if slot.as_ref() == Some(item_id) {
                    return Signal::None;
                }
                *slot = Some(item_id.clone());
                Signal::View
            }
            ThreadLive::TextDone { item_id } => {
                self.ended(item_id);
                Signal::View
            }
            ThreadLive::Reset { .. } => {
                *self = Self::default();
                Signal::RunEdge
            }
            _ => Signal::None,
        }
    }

    fn line(&mut self, seq: u64, event: &LogEvent) -> Signal {
        match event {
            LogEvent::RunStarted(_) | LogEvent::RunFinished(_) => {
                *self = Self::default();
                Signal::RunEdge
            }
            LogEvent::ItemCompleted(done) => {
                self.ended(&done.item.id);
                self.take_plan(&done.item);
                Signal::View
            }
            LogEvent::RequestOpened(request) => {
                if !self.open.contains(&request.request_id) {
                    self.open.push(request.request_id.clone());
                }
                Signal::View
            }
            LogEvent::RequestResolved(request) => {
                self.open.retain(|id| id != &request.request_id);
                Signal::View
            }
            LogEvent::UserNotified(note) if note.kind == NotifyKind::Result => Signal::Answer(seq),
            _ => Signal::None,
        }
    }

    fn started(&mut self, item: &TurnItem) {
        self.take_plan(item);
        let Some(phase) = phase_of(&item.body) else {
            return;
        };
        if let Some(known) = self.running.iter_mut().find(|(id, _)| id == &item.id) {
            known.1 = phase;
            return;
        }
        if self.running.len() >= MAX_RUNNING {
            self.running.remove(0);
        }
        self.running.push((item.id.clone(), phase));
    }

    fn ended(&mut self, id: &ItemId) {
        self.running.retain(|(known, _)| known != id);
        for slot in [&mut self.writing, &mut self.thinking] {
            if slot.as_ref() == Some(id) {
                *slot = None;
            }
        }
    }

    /// The turn's own plan; a nested agent's list is not the person's checklist.
    fn take_plan(&mut self, item: &TurnItem) {
        if let TurnItemBody::TodoList { steps, .. } = &item.body
            && item.parent_item_id.is_none()
        {
            self.plan = steps
                .iter()
                .map(|step| Step {
                    text: step.text.clone(),
                    state: match step.status {
                        PlanStepStatus::Completed => StepState::Done,
                        PlanStepStatus::Running => StepState::Running,
                        _ => StepState::Pending,
                    },
                })
                .collect();
        }
    }
}

fn phase_of(body: &TurnItemBody) -> Option<Phase> {
    Some(match body {
        TurnItemBody::CommandExecution {
            input,
            command_actions,
            ..
        } => command_phase(input, command_actions.as_deref().unwrap_or_default()),
        TurnItemBody::FileChange { .. } => Phase::Editing,
        TurnItemBody::WebSearch { .. } => Phase::Web,
        TurnItemBody::FileSearch { .. } => Phase::Searching,
        TurnItemBody::ScreenCell { .. } => Phase::Screen,
        TurnItemBody::Subagent { .. } => Phase::Helpers,
        TurnItemBody::Compaction { .. } => Phase::Tidying,
        TurnItemBody::Reasoning { .. } => Phase::Thinking,
        TurnItemBody::DynamicTool { tool_name, .. } => tool_phase(tool_name.as_deref()),
        _ => return None,
    })
}

fn command_phase(input: &str, actions: &[CommandAction]) -> Phase {
    if runs_tests(input) {
        return Phase::Testing;
    }
    if actions.is_empty() {
        return Phase::Command;
    }
    if actions
        .iter()
        .all(|a| matches!(a, CommandAction::Search { .. }))
    {
        return Phase::Searching;
    }
    Phase::Reading
}

/// Test runners by the words that start them, wherever a shell wrapper or a filter puts them
/// (`pnpm --filter web test`).
fn runs_tests(input: &str) -> bool {
    const TOOLS: [&str; 10] = [
        "cargo",
        "go",
        "npm",
        "pnpm",
        "yarn",
        "bun",
        "swift",
        "deno",
        "dotnet",
        "xcodebuild",
    ];
    const SINGLE: [&str; 6] = ["pytest", "vitest", "jest", "rspec", "ctest", "phpunit"];
    let words: Vec<&str> = input
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '|' | '(' | ')'))
        .filter(|w| !w.is_empty())
        .take(256)
        .collect();
    words.iter().enumerate().any(|(i, word)| {
        let word = word.rsplit('/').next().unwrap_or(word);
        SINGLE.contains(&word)
            || (TOOLS.contains(&word)
                && words[i + 1..]
                    .iter()
                    .take(4)
                    .any(|w| matches!(*w, "test" | "nextest")))
    })
}

fn tool_phase(name: Option<&str>) -> Phase {
    let name = name.unwrap_or_default().to_ascii_lowercase();
    if ["screen", "browser", "computer"]
        .iter()
        .any(|word| name.contains(word))
    {
        Phase::Screen
    } else {
        Phase::Tool
    }
}

#[cfg(test)]
#[path = "projector_tests.rs"]
mod tests;
