//! Wave 22-R R1 exports for context compaction: its state and label, and whether the next send
//! compacts first. The rules are in goat2_client_core::thread_control.

use goat2_client_core::thread_control::{
    self as core_tc, CompactBeforeSendBlock, CompactBeforeSendDecision, CompactBeforeSendInput,
    CompactionPhase, CompactionState, IdleCompactionMode,
};

use super::{FfiThreadControlError, run_contained};

/// How far a context compaction is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCompactionPhase {
    Compacting,
    Completed,
    Failed,
    Stopped,
}

impl From<CompactionPhase> for FfiCompactionPhase {
    fn from(v: CompactionPhase) -> Self {
        match v {
            CompactionPhase::Compacting => Self::Compacting,
            CompactionPhase::Completed => Self::Completed,
            CompactionPhase::Failed => Self::Failed,
            CompactionPhase::Stopped => Self::Stopped,
        }
    }
}

/// The compaction of the running turn, or how the last turn's one ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCompactionState {
    pub phase: FfiCompactionPhase,
    pub label: String,
    pub before_tokens: Option<u64>,
    pub after_tokens: Option<u64>,
}

impl From<CompactionState> for FfiCompactionState {
    fn from(v: CompactionState) -> Self {
        Self {
            phase: v.phase.into(),
            label: v.label,
            before_tokens: v.before_tokens,
            after_tokens: v.after_tokens,
        }
    }
}

/// When GOAT compacts a thread that sat idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiIdleCompactionMode {
    OnReturn,
    BeforeCacheExpires,
    Off,
}

impl From<IdleCompactionMode> for FfiIdleCompactionMode {
    fn from(v: IdleCompactionMode) -> Self {
        match v {
            IdleCompactionMode::OnReturn => Self::OnReturn,
            IdleCompactionMode::BeforeCacheExpires => Self::BeforeCacheExpires,
            IdleCompactionMode::Off => Self::Off,
        }
    }
}

impl From<FfiIdleCompactionMode> for IdleCompactionMode {
    fn from(v: FfiIdleCompactionMode) -> Self {
        match v {
            FfiIdleCompactionMode::OnReturn => Self::OnReturn,
            FfiIdleCompactionMode::BeforeCacheExpires => Self::BeforeCacheExpires,
            FfiIdleCompactionMode::Off => Self::Off,
        }
    }
}

/// What the composer knows when it decides whether the next send compacts first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCompactBeforeSendInput {
    /// Driver of the provider instance the next message goes to.
    pub driver: Option<String>,
    /// From resolve_idle_compaction.
    pub idle_compaction: FfiIdleCompactionMode,
    /// The provider lists a compact slash command.
    pub supports_compact_command: bool,
    /// Nothing runs, compacts or waits in the outbox.
    pub thread_idle: bool,
    /// The provider holds a conversation besides compaction commands.
    pub has_conversation: bool,
    /// The next message goes to another conversation, which starts fresh.
    pub has_pending_handoff: bool,
    pub has_open_request: bool,
    pub queue_held: bool,
    /// From resume_compaction_dismissed, for any answered question of the thread.
    pub dismissed: bool,
    /// The person chose to keep the full history for the next send.
    pub keep_full_history: bool,
    /// The composer's text.
    pub text: String,
    /// Context tokens of the conversation.
    pub used_tokens: Option<u64>,
    /// Time of the used_tokens report.
    pub usage_updated_at_ms: Option<i64>,
    /// Lifetime of the provider's prompt cache, when it reports one.
    #[uniffi(default = None)]
    pub prompt_cache_ttl_ms: Option<i64>,
    /// End of the newest completed compaction.
    #[uniffi(default = None)]
    pub compacted_at_ms: Option<i64>,
    /// Tokens that compaction left.
    #[uniffi(default = None)]
    pub compacted_tokens: Option<u64>,
    pub now_ms: i64,
}

impl From<FfiCompactBeforeSendInput> for CompactBeforeSendInput {
    fn from(v: FfiCompactBeforeSendInput) -> Self {
        Self {
            driver: v.driver,
            idle_compaction: v.idle_compaction.into(),
            supports_compact_command: v.supports_compact_command,
            thread_idle: v.thread_idle,
            has_conversation: v.has_conversation,
            has_pending_handoff: v.has_pending_handoff,
            has_open_request: v.has_open_request,
            queue_held: v.queue_held,
            dismissed: v.dismissed,
            keep_full_history: v.keep_full_history,
            text: v.text,
            used_tokens: v.used_tokens,
            usage_updated_at_ms: v.usage_updated_at_ms,
            prompt_cache_ttl_ms: v.prompt_cache_ttl_ms,
            compacted_at_ms: v.compacted_at_ms,
            compacted_tokens: v.compacted_tokens,
            now_ms: v.now_ms,
        }
    }
}

/// Why the next send does not compact first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCompactBeforeSendBlock {
    /// The provider is not Claude, or has no compact command.
    Provider,
    Busy,
    /// The text is a compaction command itself.
    CompactCommand,
    Off,
    Handoff,
    OpenRequest,
    QueueHeld,
    NoConversation,
    Dismissed,
    UnknownUsage,
    SmallContext,
    /// The prompt cache may still be warm. eligible_at_ms says when it is not.
    Recent,
}

impl From<CompactBeforeSendBlock> for FfiCompactBeforeSendBlock {
    fn from(v: CompactBeforeSendBlock) -> Self {
        match v {
            CompactBeforeSendBlock::Provider => Self::Provider,
            CompactBeforeSendBlock::Busy => Self::Busy,
            CompactBeforeSendBlock::CompactCommand => Self::CompactCommand,
            CompactBeforeSendBlock::Off => Self::Off,
            CompactBeforeSendBlock::Handoff => Self::Handoff,
            CompactBeforeSendBlock::OpenRequest => Self::OpenRequest,
            CompactBeforeSendBlock::QueueHeld => Self::QueueHeld,
            CompactBeforeSendBlock::NoConversation => Self::NoConversation,
            CompactBeforeSendBlock::Dismissed => Self::Dismissed,
            CompactBeforeSendBlock::UnknownUsage => Self::UnknownUsage,
            CompactBeforeSendBlock::SmallContext => Self::SmallContext,
            CompactBeforeSendBlock::Recent => Self::Recent,
        }
    }
}

/// Whether the next send compacts first, and the notice that says so.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCompactBeforeSendDecision {
    /// Tokens the offer names. None when there is no offer.
    pub tokens: Option<u64>,
    /// Send /compact before the message.
    pub compacts: bool,
    pub notice: Option<String>,
    pub block: Option<FfiCompactBeforeSendBlock>,
    /// When the offer starts if nothing changes, set with Recent.
    pub eligible_at_ms: Option<i64>,
}

impl From<CompactBeforeSendDecision> for FfiCompactBeforeSendDecision {
    fn from(v: CompactBeforeSendDecision) -> Self {
        Self {
            tokens: v.tokens,
            compacts: v.compacts,
            notice: v.notice,
            block: v.block.map(Into::into),
            eligible_at_ms: v.eligible_at_ms,
        }
    }
}

/// State and label of a compaction item from its status and token counts.
#[uniffi::export]
pub fn compaction_state(
    status: String,
    before_tokens: Option<u64>,
    after_tokens: Option<u64>,
) -> Result<FfiCompactionState, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::compaction_state(&status, before_tokens, after_tokens).into()))
}

/// 293611 reads 294K.
#[uniffi::export]
pub fn format_token_count(value: u64) -> Result<String, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::format_token_count(value)))
}

/// Whether the host runs this text as a compaction on this driver.
#[uniffi::export]
pub fn is_compact_command(
    text: String,
    driver: Option<String>,
) -> Result<bool, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::is_compact_command(&text, driver.as_deref())))
}

/// The idle compaction mode of a provider instance, from the server settings object.
#[uniffi::export]
pub fn resolve_idle_compaction(
    server_settings_json: String,
    provider_instance_id: String,
) -> Result<FfiIdleCompactionMode, FfiThreadControlError> {
    run_contained(|| {
        core_tc::resolve_idle_compaction(&server_settings_json, &provider_instance_id)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Whether an answered question told Claude to stop asking about compaction. answers_json is the
/// answers object of one resolved question request.
#[uniffi::export]
pub fn resume_compaction_dismissed(answers_json: String) -> Result<bool, FfiThreadControlError> {
    run_contained(|| core_tc::resume_compaction_dismissed(&answers_json).map_err(Into::into))
}

/// Whether the next plain send into an idle thread sends /compact first.
#[uniffi::export]
pub fn compact_before_send(
    input: FfiCompactBeforeSendInput,
) -> Result<FfiCompactBeforeSendDecision, FfiThreadControlError> {
    run_contained(|| Ok(core_tc::compact_before_send(&input.into()).into()))
}
