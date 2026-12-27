// Parity-Pair: packages/goat2-client/src/followUpMode.ts
//! Controls of the running turn: Stop and Force stop, steering, the mode a follow-up is sent with
//! and the "Starting Codex" label. One rule for the iOS and Android apps, matching
//! apps/web/src/threads/thread-mode/useThreadRunControls.ts,
//! packages/client-runtime/src/state/threadWorkflows.ts, packages/goat2-client/src/followUpMode.ts
//! and packages/client-runtime/src/state/threadExecution.ts.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::compaction::CompactionState;
use super::provider_wait::ProviderWaitPresentation;
use super::resend_fold_types::json_str_trimmed;
use super::trim_non_empty;

/// How long a Stop may go unanswered. The host uses the same time (stop_unresponsive_after).
pub const STOP_UNRESPONSIVE_MS: i64 = 10_000;

// ---- Stop -------------------------------------------------------------------------------------

/// ThreadCard.runStop: a Stop the engine has not finished yet, from any device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunStopSignal {
    pub run_id: String,
    pub requested_at: String,
    pub unresponsive_at: Option<String>,
    /// The Stop is for background work that outlives its run.
    pub background: bool,
}

impl RunStopSignal {
    pub(crate) fn parse(stop: &Map<String, Value>) -> Option<Self> {
        Some(Self {
            run_id: json_str_trimmed(stop, "runId")?,
            requested_at: json_str_trimmed(stop, "requestedAt").unwrap_or_default(),
            unresponsive_at: json_str_trimmed(stop, "unresponsiveAt"),
            background: stop.get("background").and_then(Value::as_bool) == Some(true),
        })
    }
}

/// A Stop pressed on this device that the card may not show yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalStopRequest {
    /// None when Stop was pressed before the run had an id. It then counts only until a run id is
    /// known: set the id here once the person's Stop is known to be for that run.
    pub run_id: Option<String>,
    pub requested_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunStopInput {
    pub host_stop: Option<RunStopSignal>,
    pub local_stop: Option<LocalStopRequest>,
    pub active_run_id: Option<String>,
    /// The thread works although its run has no id yet.
    pub thread_busy: bool,
    pub fenced: bool,
    /// Some(false) when no background work of the thread is left, so a Stop for it is over.
    pub has_pending_background_work: Option<bool>,
    /// The person may force stop this thread, and this app can send the command.
    pub can_force_stop: bool,
    /// Engine driver such as codex.
    pub driver: Option<String>,
    /// A vendor runs the agent, so only the vendor can stop it.
    pub is_cloud_task: bool,
    /// The provider session's ownsProcess capability, when known.
    pub session_owns_process: Option<bool>,
    pub now_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStopPhase {
    Stopping,
    /// The agent has not answered the Stop in time.
    Unresponsive,
}

/// What to show for a Stop that has not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStopState {
    pub phase: RunStopPhase,
    pub label: String,
    pub run_id: Option<String>,
    /// The run is over and the Stop is for its background work.
    pub background: bool,
    /// Only this device knows of the Stop so far.
    pub is_local: bool,
    /// Offer Force stop, for run_id. Only once the host says the agent did not answer.
    pub can_force_stop: bool,
    /// Whether the Stop button takes another press.
    pub can_request_stop: bool,
    /// When a Stop from this device turns unresponsive, so the app can ask again then.
    pub recheck_at_ms: Option<i64>,
}

/// Whether Force stop can end this agent. OpenCode may run on a server GOAT did not start, so it
/// needs proof that the session owns its process.
pub fn force_stop_supported(
    driver: Option<&str>,
    is_cloud_task: bool,
    session_owns_process: Option<bool>,
) -> bool {
    !is_cloud_task && (driver != Some("opencode") || session_owns_process == Some(true))
}

pub fn resolve_run_stop(input: &RunStopInput) -> Option<RunStopState> {
    if input.fenced {
        return None;
    }
    let active = input.active_run_id.as_deref();
    let host = input.host_stop.as_ref().filter(|stop| {
        active == Some(stop.run_id.as_str())
            || (stop.background
                && stop.unresponsive_at.is_some()
                && input.has_pending_background_work != Some(false))
    });
    let local = input
        .local_stop
        .as_ref()
        .filter(|stop| match (stop.run_id.as_deref(), active) {
            (stopped, Some(active)) => stopped == Some(active),
            (_, None) => input.thread_busy,
        });
    let run_id = match (host, local) {
        (Some(stop), _) => Some(stop.run_id.clone()),
        (None, Some(stop)) => stop.run_id.clone(),
        (None, None) => return None,
    };
    // A local Stop only adds its timeout to a host Stop for the same run.
    let deadline = local
        .filter(|stop| host.is_none() || stop.run_id == run_id)
        .map(|stop| stop.requested_at_ms.saturating_add(STOP_UNRESPONSIVE_MS));
    let host_gave_up = host.is_some_and(|stop| stop.unresponsive_at.is_some());
    let unresponsive = host_gave_up || deadline.is_some_and(|deadline| input.now_ms >= deadline);
    let supported = force_stop_supported(
        input.driver.as_deref(),
        input.is_cloud_task,
        input.session_owns_process,
    );
    Some(RunStopState {
        phase: if unresponsive {
            RunStopPhase::Unresponsive
        } else {
            RunStopPhase::Stopping
        },
        label: if unresponsive {
            "Not responding to Stop"
        } else {
            "Stopping…"
        }
        .to_owned(),
        can_force_stop: host_gave_up && input.can_force_stop && supported,
        can_request_stop: unresponsive,
        background: host.is_some_and(|stop| active != Some(stop.run_id.as_str())),
        is_local: host.is_none(),
        recheck_at_ms: deadline.filter(|_| !unresponsive),
        run_id,
    })
}

// ---- Steer ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteerInput {
    pub run_active: bool,
    pub fenced: bool,
    /// The engine has not taken the run yet.
    pub run_starting: bool,
    pub stop_requested: bool,
    /// The turn is a /compact command, or one waits to be sent.
    pub compact_command_active: bool,
    /// Automatic compaction runs inside the turn.
    pub compaction_running: bool,
    /// The provider's activeSteeringDuringCompaction capability.
    pub steers_during_compaction: bool,
    /// ThreadCard.canPromoteToSteer. None from an older or a remote host, which then decides.
    pub host_can_promote: Option<bool>,
    /// Whether the provider can steer at all, when known.
    pub supports_steering: Option<bool>,
}

/// Why nothing can be steered into the turn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerBlockReason {
    Fenced,
    NoActiveRun,
    StopRequested,
    Compacting,
    NotSupported,
    RunStarting,
    HostRefuses,
}

/// None when a message can be steered into the running turn.
pub fn steer_block_reason(input: &SteerInput) -> Option<SteerBlockReason> {
    let compacting = input.compact_command_active
        || (input.compaction_running && !input.steers_during_compaction);
    [
        (input.fenced, SteerBlockReason::Fenced),
        (!input.run_active, SteerBlockReason::NoActiveRun),
        (input.stop_requested, SteerBlockReason::StopRequested),
        (compacting, SteerBlockReason::Compacting),
        (
            input.supports_steering == Some(false),
            SteerBlockReason::NotSupported,
        ),
        (input.run_starting, SteerBlockReason::RunStarting),
        (
            input.host_can_promote == Some(false),
            SteerBlockReason::HostRefuses,
        ),
    ]
    .into_iter()
    .find_map(|(blocked, reason)| blocked.then_some(reason))
}

// ---- Follow-up mode ---------------------------------------------------------------------------

/// Settings > Threads > Follow-up behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpBehavior {
    Queue,
    Steer,
}

/// The mode of send_message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpMode {
    Steer,
    Followup,
    Collect,
}

impl FollowUpMode {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::Followup => "followup",
            Self::Collect => "collect",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FollowUpModeInput {
    /// ThreadCard.followUpMode. Bot chats and threads follow the same rule.
    pub card_follow_up_mode: Option<String>,
    /// The person's setting. It decides while a turn runs, except in a collect thread.
    pub follow_up_behavior: Option<FollowUpBehavior>,
    pub running: bool,
    /// The person asked for the opposite action for this one message.
    pub alternate_modifier: bool,
    /// [steer_block_reason] gave a reason, so a steer would be refused.
    pub steer_blocked: bool,
    /// The message answers an open approval, so it goes into the waiting turn.
    pub redirects_approval: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowUpDecision {
    pub mode: FollowUpMode,
    /// What the opposite action sends. None when there is only one choice.
    pub alternate_mode: Option<FollowUpMode>,
    /// The message would steer, but is queued because the turn takes no steer now.
    pub steer_unavailable: bool,
}

/// The mode for the next message of a thread or a bot chat.
pub fn resolve_follow_up_mode(input: &FollowUpModeInput) -> FollowUpDecision {
    let only = |mode| FollowUpDecision {
        mode,
        alternate_mode: None,
        steer_unavailable: false,
    };
    let card_mode = input.card_follow_up_mode.as_deref();
    let thread_steers = card_mode == Some("steer");
    if input.running && input.redirects_approval && !input.steer_blocked {
        return only(FollowUpMode::Steer);
    }
    if card_mode == Some("collect") {
        return only(FollowUpMode::Collect);
    }
    if !input.running {
        return only(if thread_steers {
            FollowUpMode::Steer
        } else {
            FollowUpMode::Followup
        });
    }
    let setting_steers = input.follow_up_behavior.map_or(thread_steers, |behavior| {
        behavior == FollowUpBehavior::Steer
    });
    let steers = setting_steers != input.alternate_modifier;
    if input.steer_blocked {
        return FollowUpDecision {
            steer_unavailable: steers,
            ..only(FollowUpMode::Followup)
        };
    }
    let (mode, other) = if steers {
        (FollowUpMode::Steer, FollowUpMode::Followup)
    } else {
        (FollowUpMode::Followup, FollowUpMode::Steer)
    };
    FollowUpDecision {
        mode,
        alternate_mode: Some(other),
        steer_unavailable: false,
    }
}

// ---- Starting label ---------------------------------------------------------------------------

/// Label of the live row while the provider starts and its turn shows nothing yet. display_name
/// is the provider instance's own name, used for agents from the ACP registry.
pub fn provider_starting_label(driver: Option<&str>, display_name: Option<&str>) -> String {
    let name = match driver.unwrap_or_default() {
        "antigravity" => Some("Antigravity"),
        "codex" => Some("Codex"),
        "claudeAgent" => Some("Claude"),
        "cursor" => Some("Cursor"),
        "grok" => Some("Grok"),
        "fx" => Some("fx"),
        "aside" => Some("Aside"),
        "muse" => Some("Muse Code"),
        "pi" => Some("Pi"),
        "omo" => Some("OmO"),
        "opencode" => Some("OpenCode"),
        "acpRegistry" => display_name.and_then(trim_non_empty),
        _ => None,
    };
    name.map_or_else(|| "Starting".to_owned(), |name| format!("Starting {name}"))
}

// ---- Projected state --------------------------------------------------------------------------

/// What only the device knows: its clock, the person's setting and rights, and a Stop it just
/// sent. The default is a device that knows none of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LocalTurnInput {
    pub now_ms: i64,
    pub local_stop: Option<LocalStopRequest>,
    pub thread_busy: bool,
    pub has_pending_background_work: Option<bool>,
    pub can_force_stop: bool,
    pub is_cloud_task: bool,
    pub session_owns_process: Option<bool>,
    pub follow_up_behavior: Option<FollowUpBehavior>,
    pub alternate_modifier: bool,
    pub redirects_approval: bool,
    pub supports_steering: Option<bool>,
    pub steers_during_compaction: bool,
    /// A /compact waits in this device's outbox.
    pub local_compact_pending: bool,
    /// Driver of the thread's provider instance, for a card without an engine session.
    pub driver: Option<String>,
    /// Name of the thread's provider instance.
    pub provider_display_name: Option<String>,
    /// The newest message the device holds, checked against a silence notice.
    pub last_activity_at_ms: Option<i64>,
}

/// Everything the thread screen and the bot chat show about the running turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnControlState {
    pub run_stop: Option<RunStopState>,
    pub can_promote_to_steer: bool,
    pub steer_block_reason: Option<SteerBlockReason>,
    /// Queued messages that can be steered now. One with its own model has to start its own turn.
    pub promotable_input_ids: Vec<String>,
    pub follow_up: FollowUpDecision,
    pub provider_wait: Option<ProviderWaitPresentation>,
    pub compaction: Option<CompactionState>,
    pub provider_starting_label: Option<String>,
}
