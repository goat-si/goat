//! What an agent's output means for the turn, and when a quiet turn is over.

use goat2_contracts::TurnItemStatus;
use serde_json::Value;

/// What a stdout line is, before JSON-RPC sees it (v1 `transformStdout`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StdoutLine {
    Json,
    Drop,
    /// A sign-in URL the agent printed; the line is dropped.
    AuthUrl(String),
    /// The line breaks the protocol: the connection ends with this reason (v1 a `transformStdout`
    /// failure, e.g. Antigravity's invalid sign-in URL).
    Fail(String),
}

/// What a stderr line means (v1 `onStderr`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StderrLine {
    Ignore,
    /// A sign-in URL the agent printed.
    AuthUrl(String),
    /// The agent can no longer run a turn (v1 an `onStderr` transport error): the open turn fails
    /// with this message and the process is replaced on the next turn.
    Fail(String),
    /// The agent's persisted session history is poisoned (e.g. corrupted thinking signature): fail
    /// the open turn, retire the current session id so the next turn opens a fresh session, and
    /// replace the process.
    FailAndRetire(String),
}

/// Something an extension notification means for the turn.
#[derive(Debug, Clone, PartialEq)]
pub enum FlavorEvent {
    /// Treat as a `session/update` params object.
    SessionUpdate(Value),
    Notice {
        message: String,
        warning: bool,
    },
    AuthUrl(String),
    /// The agent finished the prompt by extension (xAI `_x.ai/session/prompt_complete`): settle the
    /// turn as if `session/prompt` answered with `stop_reason`. A `prompt_id` that is not the
    /// turn's latest prompt is stale and ignored, as is one for another session (v1
    /// xaiAcpExtension.ts:1381-1390 matches `entry.sessionId === notification.sessionId`).
    PromptComplete {
        session_id: String,
        prompt_id: Option<String>,
        stop_reason: String,
    },
    /// The agent ended the prompt with a failure by extension (xAI `stopReason` `error`,
    /// v1 `xaiAcpExtension.ts:1283-1301`): fail the turn with `message`. Stale prompt ids
    /// are ignored as for [Self::PromptComplete].
    PromptFailed {
        session_id: String,
        prompt_id: Option<String>,
        message: String,
    },
    /// The agent ended the prompt due to a usage or rate limit (e.g. xAI `stopReason: "rate_limit"`):
    /// fail the turn with `message` and emit `EngineEvent::UsageLimited` with optional `reset_at`.
    PromptUsageLimited {
        session_id: String,
        prompt_id: Option<String>,
        message: String,
        reset_at: Option<String>,
    },
    /// The agent retries its provider after `failure` and the turn goes on. An agent that does not number its
    /// attempts leaves `retry.attempt` 0: they are then counted in the turn. Ignored for another session.
    ProviderRetry {
        session_id: String,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
    },
    /// v1 `AcpAdapterV2ExtensionContext.finishSubagent` (`adapterFlavor.ts:78-83`): an extension
    /// reported that the child session of a native subagent ended (Copilot `subagent.completed`, xAI
    /// `subagent_finished`).
    FinishSubagent {
        session_id: String,
        child_session_id: String,
        status: TurnItemStatus,
        result: Option<String>,
    },
    /// v1 `reportForegroundWork` (`adapterFlavor.ts:91-98`, `adapter.ts:5440-5478`): the agent's
    /// foreground work started (`running`) or went idle. An idle after a `running` seen during
    /// the turn settles it as completed, for agents that hold `session/prompt` past their work.
    ForegroundWork {
        session_id: String,
        running: bool,
    },
    /// A background task started or ended (v1 `applyBackgroundTaskMutation`, xAI
    /// `x.ai/task_backgrounded` / `x.ai/task_completed`). Ignored for another session.
    BackgroundTask {
        session_id: String,
        task_id: String,
        status: BackgroundStatus,
        output: Option<String>,
    },
}

/// v1 background task status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundStatus {
    Running,
    Completed,
    Failed,
}

/// A change to a background task's tool (v1 `extractBackgroundTaskCompletion` /
/// `extractBackgroundToolMutation` entries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundMutation {
    pub task_id: String,
    pub status: BackgroundStatus,
    /// Shared: one injected message can end several tasks with the same text (round 7 part 4.1).
    pub append_output: std::sync::Arc<str>,
}

/// Idle turn-settlement policy for ACP agents whose `session/prompt` RPC can remain open
/// indefinitely after the agent stops making progress (e.g. Antigravity holding `session/prompt`
/// open for a native `schedule` timer or a dropped JSON-RPC prompt response).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleTurnSettlement {
    /// Quiet window when the turn invoked a non-failed native `schedule` tool (even while the
    /// schedule tool call remains `in_progress` or with no trailing assistant text). Settles as
    /// `Done` and recycles the process so the lingering timer dies.
    pub after_schedule: std::time::Duration,
    /// Silence window (GOAT 1: 15 minutes) when no native `schedule` tool was seen and no
    /// foreground tools, subagents, deferred work, or pending requests are open. Fails the turn
    /// with an explicit warning notice and recycles the agent so queued follow-ups never starve.
    pub after_silence: std::time::Duration,
}

/// Fast `DONE` settlement policy backed by the agent's on-disk session transcript (e.g.
/// Antigravity's `transcript.jsonl`), used when `session/prompt` stays open after the agent has
/// already persisted a terminal `PLANNER_RESPONSE` (`status == "DONE"`, empty `tool_calls`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptSettlementPolicy {
    /// Quiet window after assistant output before polling the transcript for terminal `DONE`.
    pub settle_delay: std::time::Duration,
    /// Fallback poll interval when the transcript has not yet recorded terminal `DONE`.
    pub poll_interval: std::time::Duration,
    /// Maximum polling window from when output went quiet before falling back to normal
    /// idle/silence settlement.
    pub ceiling: std::time::Duration,
}
