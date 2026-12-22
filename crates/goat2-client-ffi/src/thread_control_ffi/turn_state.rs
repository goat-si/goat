//! Wave 22-R R1 exports for the running turn: Stop and Force stop, steering, follow-up mode, the
//! wait for a model and the starting label. The rules are in goat2_client_core::thread_control.

use goat2_client_core::thread_control::{
    self as core_tc, FollowUpBehavior, FollowUpDecision, FollowUpMode, FollowUpModeInput,
    LocalStopRequest, LocalTurnInput, ProviderWaitDetailPart, ProviderWaitPresentation,
    ProviderWaitState, ProviderWaitTone, RunStopInput, RunStopPhase, RunStopSignal, RunStopState,
    SteerBlockReason, SteerInput, TurnControlState,
};

use super::{
    FfiCompactionState, FfiThreadControlError, ThreadControlFoldProjectorHandle, run_contained,
};

/// Phase of a Stop that has not finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRunStopPhase {
    Stopping,
    /// The agent has not answered the Stop in time.
    Unresponsive,
}

impl From<RunStopPhase> for FfiRunStopPhase {
    fn from(v: RunStopPhase) -> Self {
        match v {
            RunStopPhase::Stopping => Self::Stopping,
            RunStopPhase::Unresponsive => Self::Unresponsive,
        }
    }
}

/// ThreadCard.runStop: a Stop the engine has not finished yet, from any device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRunStopSignal {
    pub run_id: String,
    pub requested_at: String,
    #[uniffi(default = None)]
    pub unresponsive_at: Option<String>,
    pub background: bool,
}

impl From<FfiRunStopSignal> for RunStopSignal {
    fn from(v: FfiRunStopSignal) -> Self {
        Self {
            run_id: v.run_id,
            requested_at: v.requested_at,
            unresponsive_at: v.unresponsive_at,
            background: v.background,
        }
    }
}

/// A Stop pressed on this device that the card may not show yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLocalStopRequest {
    /// None when Stop was pressed before the run had an id. It counts until a run id is known.
    pub run_id: Option<String>,
    pub requested_at_ms: i64,
}

impl From<FfiLocalStopRequest> for LocalStopRequest {
    fn from(v: FfiLocalStopRequest) -> Self {
        Self {
            run_id: v.run_id,
            requested_at_ms: v.requested_at_ms,
        }
    }
}

/// What resolve_run_stop decides from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRunStopInput {
    /// ThreadCard.runStop.
    #[uniffi(default = None)]
    pub host_stop: Option<FfiRunStopSignal>,
    /// A Stop pressed on this device.
    #[uniffi(default = None)]
    pub local_stop: Option<FfiLocalStopRequest>,
    #[uniffi(default = None)]
    pub active_run_id: Option<String>,
    /// The thread works although its run has no id yet.
    #[uniffi(default = false)]
    pub thread_busy: bool,
    #[uniffi(default = false)]
    pub fenced: bool,
    /// False when no background work is left, so a Stop for it is over.
    #[uniffi(default = None)]
    pub has_pending_background_work: Option<bool>,
    /// The person may force stop, and this app can send the command.
    #[uniffi(default = false)]
    pub can_force_stop: bool,
    /// Engine driver such as codex.
    #[uniffi(default = None)]
    pub driver: Option<String>,
    #[uniffi(default = false)]
    pub is_cloud_task: bool,
    /// The provider session's ownsProcess capability, when known.
    #[uniffi(default = None)]
    pub session_owns_process: Option<bool>,
    pub now_ms: i64,
}

impl From<FfiRunStopInput> for RunStopInput {
    fn from(v: FfiRunStopInput) -> Self {
        Self {
            host_stop: v.host_stop.map(Into::into),
            local_stop: v.local_stop.map(Into::into),
            active_run_id: v.active_run_id,
            thread_busy: v.thread_busy,
            fenced: v.fenced,
            has_pending_background_work: v.has_pending_background_work,
            can_force_stop: v.can_force_stop,
            driver: v.driver,
            is_cloud_task: v.is_cloud_task,
            session_owns_process: v.session_owns_process,
            now_ms: v.now_ms,
        }
    }
}

/// What to show for a Stop that has not finished.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRunStopState {
    pub phase: FfiRunStopPhase,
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
    /// Ask again at this time: the Stop turns unresponsive then.
    pub recheck_at_ms: Option<i64>,
}

impl From<RunStopState> for FfiRunStopState {
    fn from(v: RunStopState) -> Self {
        Self {
            phase: v.phase.into(),
            label: v.label,
            run_id: v.run_id,
            background: v.background,
            is_local: v.is_local,
            can_force_stop: v.can_force_stop,
            can_request_stop: v.can_request_stop,
            recheck_at_ms: v.recheck_at_ms,
        }
    }
}

/// What steer_block_reason decides from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSteerInput {
    pub run_active: bool,
    #[uniffi(default = false)]
    pub fenced: bool,
    /// The engine has not taken the run yet.
    #[uniffi(default = false)]
    pub run_starting: bool,
    pub stop_requested: bool,
    /// The turn is a /compact command, or one waits to be sent.
    pub compact_command_active: bool,
    /// Automatic compaction runs inside the turn.
    pub compaction_running: bool,
    /// The provider's activeSteeringDuringCompaction capability.
    #[uniffi(default = false)]
    pub steers_during_compaction: bool,
    /// ThreadCard.canPromoteToSteer. None from an older or a remote host.
    #[uniffi(default = None)]
    pub host_can_promote: Option<bool>,
    #[uniffi(default = None)]
    pub supports_steering: Option<bool>,
}

impl From<FfiSteerInput> for SteerInput {
    fn from(v: FfiSteerInput) -> Self {
        Self {
            run_active: v.run_active,
            fenced: v.fenced,
            run_starting: v.run_starting,
            stop_requested: v.stop_requested,
            compact_command_active: v.compact_command_active,
            compaction_running: v.compaction_running,
            steers_during_compaction: v.steers_during_compaction,
            host_can_promote: v.host_can_promote,
            supports_steering: v.supports_steering,
        }
    }
}

/// Why nothing can be steered into the turn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSteerBlockReason {
    Fenced,
    NoActiveRun,
    StopRequested,
    Compacting,
    NotSupported,
    /// The engine has not taken the run yet.
    RunStarting,
    /// The card says the turn takes no steer now.
    HostRefuses,
}

impl From<SteerBlockReason> for FfiSteerBlockReason {
    fn from(v: SteerBlockReason) -> Self {
        match v {
            SteerBlockReason::Fenced => Self::Fenced,
            SteerBlockReason::NoActiveRun => Self::NoActiveRun,
            SteerBlockReason::StopRequested => Self::StopRequested,
            SteerBlockReason::Compacting => Self::Compacting,
            SteerBlockReason::NotSupported => Self::NotSupported,
            SteerBlockReason::RunStarting => Self::RunStarting,
            SteerBlockReason::HostRefuses => Self::HostRefuses,
        }
    }
}

/// Settings > Threads > Follow-up behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFollowUpBehavior {
    Queue,
    Steer,
}

impl From<FfiFollowUpBehavior> for FollowUpBehavior {
    fn from(v: FfiFollowUpBehavior) -> Self {
        match v {
            FfiFollowUpBehavior::Queue => Self::Queue,
            FfiFollowUpBehavior::Steer => Self::Steer,
        }
    }
}

/// The mode of send_message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFollowUpMode {
    Steer,
    Followup,
    Collect,
}

impl From<FollowUpMode> for FfiFollowUpMode {
    fn from(v: FollowUpMode) -> Self {
        match v {
            FollowUpMode::Steer => Self::Steer,
            FollowUpMode::Followup => Self::Followup,
            FollowUpMode::Collect => Self::Collect,
        }
    }
}

/// What resolve_follow_up_mode decides from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFollowUpModeInput {
    /// ThreadCard.followUpMode. Bot chats and threads follow the same rule.
    pub card_follow_up_mode: Option<String>,
    /// The person's setting. It decides while a turn runs, except in a collect thread.
    pub follow_up_behavior: Option<FfiFollowUpBehavior>,
    pub running: bool,
    /// The person asked for the opposite action for this message.
    #[uniffi(default = false)]
    pub alternate_modifier: bool,
    /// steer_block_reason gave a reason.
    pub steer_blocked: bool,
    /// The message answers an open approval.
    #[uniffi(default = false)]
    pub redirects_approval: bool,
}

impl From<FfiFollowUpModeInput> for FollowUpModeInput {
    fn from(v: FfiFollowUpModeInput) -> Self {
        Self {
            card_follow_up_mode: v.card_follow_up_mode,
            follow_up_behavior: v.follow_up_behavior.map(Into::into),
            running: v.running,
            alternate_modifier: v.alternate_modifier,
            steer_blocked: v.steer_blocked,
            redirects_approval: v.redirects_approval,
        }
    }
}

/// How the next message is sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFollowUpDecision {
    pub mode: FfiFollowUpMode,
    /// The mode field of the send_message command.
    pub wire_mode: String,
    /// What the opposite action sends. None when there is only one choice.
    pub alternate_mode: Option<FfiFollowUpMode>,
    /// The message would steer, but is queued because the turn takes no steer now.
    pub steer_unavailable: bool,
}

impl From<FollowUpDecision> for FfiFollowUpDecision {
    fn from(v: FollowUpDecision) -> Self {
        Self {
            mode: v.mode.into(),
            wire_mode: v.mode.wire().to_owned(),
            alternate_mode: v.alternate_mode.map(Into::into),
            steer_unavailable: v.steer_unavailable,
        }
    }
}

/// State of a run that waits on its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProviderWaitState {
    Retrying,
    Silent,
    /// The host gave up. A person can retry or change the model.
    Exhausted,
}

impl From<ProviderWaitState> for FfiProviderWaitState {
    fn from(v: ProviderWaitState) -> Self {
        match v {
            ProviderWaitState::Retrying => Self::Retrying,
            ProviderWaitState::Silent => Self::Silent,
            ProviderWaitState::Exhausted => Self::Exhausted,
        }
    }
}

/// Color of the notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProviderWaitTone {
    Warning,
    Error,
}

impl From<ProviderWaitTone> for FfiProviderWaitTone {
    fn from(v: ProviderWaitTone) -> Self {
        match v {
            ProviderWaitTone::Warning => Self::Warning,
            ProviderWaitTone::Error => Self::Error,
        }
    }
}

/// One phrase of a provider wait notice.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderWaitDetailPart {
    /// Holds {time} where the app puts time in the person's clock format.
    pub text: String,
    /// RFC 3339.
    pub time: Option<String>,
}

impl From<ProviderWaitDetailPart> for FfiProviderWaitDetailPart {
    fn from(v: ProviderWaitDetailPart) -> Self {
        Self {
            text: v.text,
            time: v.time,
        }
    }
}

/// The notice above the composer while a run waits on its model, with the facts behind it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderWaitPresentation {
    pub state: FfiProviderWaitState,
    pub tone: FfiProviderWaitTone,
    pub title: String,
    /// Phrases of the second line, joined with " · ".
    pub detail_parts: Vec<FfiProviderWaitDetailPart>,
    /// Retry (retry_thread) sends this run's messages again.
    pub run_id: String,
    /// Offer Retry and Change model.
    pub offer_recovery: bool,
    /// Host failure class such as usage_limit.
    pub cause: Option<String>,
    pub attempt: Option<u64>,
    pub max_attempts: Option<u64>,
    pub retry_delay_ms: Option<u64>,
    pub since: Option<String>,
    pub next_retry_at: Option<String>,
    pub gives_up_at: Option<String>,
}

impl From<ProviderWaitPresentation> for FfiProviderWaitPresentation {
    fn from(v: ProviderWaitPresentation) -> Self {
        Self {
            state: v.state.into(),
            tone: v.tone.into(),
            title: v.title,
            detail_parts: v.detail_parts.into_iter().map(Into::into).collect(),
            run_id: v.run_id,
            offer_recovery: v.offer_recovery,
            cause: v.cause,
            attempt: v.attempt,
            max_attempts: v.max_attempts,
            retry_delay_ms: v.retry_delay_ms,
            since: v.since,
            next_retry_at: v.next_retry_at,
            gives_up_at: v.gives_up_at,
        }
    }
}

/// What only the device knows: its clock, the person's setting and rights, and a Stop it just sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLocalTurnInput {
    pub now_ms: i64,
    /// A Stop pressed on this device.
    #[uniffi(default = None)]
    pub local_stop: Option<FfiLocalStopRequest>,
    #[uniffi(default = false)]
    pub thread_busy: bool,
    #[uniffi(default = None)]
    pub has_pending_background_work: Option<bool>,
    #[uniffi(default = false)]
    pub can_force_stop: bool,
    #[uniffi(default = false)]
    pub is_cloud_task: bool,
    #[uniffi(default = None)]
    pub session_owns_process: Option<bool>,
    #[uniffi(default = None)]
    pub follow_up_behavior: Option<FfiFollowUpBehavior>,
    #[uniffi(default = false)]
    pub alternate_modifier: bool,
    #[uniffi(default = false)]
    pub redirects_approval: bool,
    #[uniffi(default = None)]
    pub supports_steering: Option<bool>,
    #[uniffi(default = false)]
    pub steers_during_compaction: bool,
    /// A /compact waits in this device's outbox.
    #[uniffi(default = false)]
    pub local_compact_pending: bool,
    /// Driver of the thread's provider instance, for a card without an engine session.
    #[uniffi(default = None)]
    pub driver: Option<String>,
    /// Name of the thread's provider instance.
    #[uniffi(default = None)]
    pub provider_display_name: Option<String>,
    /// The newest message this device holds, checked against a silence notice.
    #[uniffi(default = None)]
    pub last_activity_at_ms: Option<i64>,
}

impl From<FfiLocalTurnInput> for LocalTurnInput {
    fn from(v: FfiLocalTurnInput) -> Self {
        Self {
            now_ms: v.now_ms,
            local_stop: v.local_stop.map(Into::into),
            thread_busy: v.thread_busy,
            has_pending_background_work: v.has_pending_background_work,
            can_force_stop: v.can_force_stop,
            is_cloud_task: v.is_cloud_task,
            session_owns_process: v.session_owns_process,
            follow_up_behavior: v.follow_up_behavior.map(Into::into),
            alternate_modifier: v.alternate_modifier,
            redirects_approval: v.redirects_approval,
            supports_steering: v.supports_steering,
            steers_during_compaction: v.steers_during_compaction,
            local_compact_pending: v.local_compact_pending,
            driver: v.driver,
            provider_display_name: v.provider_display_name,
            last_activity_at_ms: v.last_activity_at_ms,
        }
    }
}

/// Everything the thread screen and the bot chat show about the running turn.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTurnControlState {
    pub run_stop: Option<FfiRunStopState>,
    pub can_promote_to_steer: bool,
    pub steer_block_reason: Option<FfiSteerBlockReason>,
    /// Queued messages that can be steered now. One with its own model starts its own turn.
    pub promotable_input_ids: Vec<String>,
    pub follow_up: FfiFollowUpDecision,
    pub provider_wait: Option<FfiProviderWaitPresentation>,
    pub compaction: Option<FfiCompactionState>,
    pub provider_starting_label: Option<String>,
}

impl From<TurnControlState> for FfiTurnControlState {
    fn from(v: TurnControlState) -> Self {
        Self {
            run_stop: v.run_stop.map(Into::into),
            can_promote_to_steer: v.can_promote_to_steer,
            steer_block_reason: v.steer_block_reason.map(Into::into),
            promotable_input_ids: v.promotable_input_ids,
            follow_up: v.follow_up.into(),
            provider_wait: v.provider_wait.map(Into::into),
            compaction: v.compaction.map(Into::into),
            provider_starting_label: v.provider_starting_label,
        }
    }
}

/// The state of an unfinished Stop, from this device or another one. None when there is none.
#[uniffi::export]
pub fn resolve_run_stop(
    input: FfiRunStopInput,
) -> Result<Option<FfiRunStopState>, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::resolve_run_stop(&input.into()).map(Into::into)))
}

/// Whether Force stop can end this agent.
#[uniffi::export]
pub fn force_stop_supported(
    driver: Option<String>,
    is_cloud_task: bool,
    session_owns_process: Option<bool>,
) -> Result<bool, FfiThreadControlError> {
    run_contained(|| {
        Ok(core_tc::force_stop_supported(
            driver.as_deref(),
            is_cloud_task,
            session_owns_process,
        ))
    })
}

/// None when a message can be steered into the running turn. A queued message also needs
/// has_model_override to be false.
#[uniffi::export]
pub fn steer_block_reason(
    input: FfiSteerInput,
) -> Result<Option<FfiSteerBlockReason>, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::steer_block_reason(&input.into()).map(Into::into)))
}

/// The mode for the next message of a thread or a bot chat.
#[uniffi::export]
pub fn resolve_follow_up_mode(
    input: FfiFollowUpModeInput,
) -> Result<FfiFollowUpDecision, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::resolve_follow_up_mode(&input.into()).into()))
}

/// Words a ThreadCard.providerWait object. None for null, for a state a newer host added, and for
/// silence that item_running or last_activity_at_ms contradicts.
#[uniffi::export]
pub fn present_provider_wait(
    wait_json: String,
    item_running: bool,
    last_activity_at_ms: Option<i64>,
) -> Result<Option<FfiProviderWaitPresentation>, FfiThreadControlError> {
    run_contained(|| {
        core_tc::present_provider_wait_json(&wait_json, item_running, last_activity_at_ms)
            .map(|wait| wait.map(Into::into))
            .map_err(Into::into)
    })
}

/// Label of the live row while the provider starts and its turn shows nothing yet, such as
/// Starting Codex. display_name is the instance's name, used for agents from the ACP registry.
#[uniffi::export]
pub fn provider_starting_label(
    driver: Option<String>,
    display_name: Option<String>,
) -> Result<String, FfiThreadControlError> {
    run_contained(|| {
        Ok(core_tc::provider_starting_label(
            driver.as_deref(),
            display_name.as_deref(),
        ))
    })
}

#[uniffi::export]
impl ThreadControlFoldProjectorHandle {
    /// The running turn for this device. For live tool state, also pass item_started and
    /// text_append frames to apply_event_json. Ask again at run_stop.recheck_at_ms.
    pub fn turn_control(
        &self,
        local: FfiLocalTurnInput,
    ) -> Result<FfiTurnControlState, FfiThreadControlError> {
        run_contained(|| {
            let proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            Ok(proj.turn_control(&local.into()).into())
        })
    }
}
