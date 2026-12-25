//! UniFFI record/enum/error bindings for Wave 20-R R-20D.

use goat2_client_core::composer_subagent as core;
use thiserror::Error;

// ============================================================================
// R-20D UniFFI Types (Triggers, Slash Router, Context Serializer)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCanonicalTriggerKind {
    Mention,
    Skill,
    SlashCommand,
    PullRequest,
}

impl From<core::ComposerTriggerKind> for FfiCanonicalTriggerKind {
    fn from(v: core::ComposerTriggerKind) -> Self {
        match v {
            core::ComposerTriggerKind::Mention => Self::Mention,
            core::ComposerTriggerKind::Skill => Self::Skill,
            core::ComposerTriggerKind::SlashCommand => Self::SlashCommand,
            core::ComposerTriggerKind::PullRequest => Self::PullRequest,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCanonicalMentionPrefix {
    Capability,
    Skill,
    App,
    Window,
    File,
    Thread,
    Tab,
}

impl From<core::MentionPrefixKind> for FfiCanonicalMentionPrefix {
    fn from(v: core::MentionPrefixKind) -> Self {
        match v {
            core::MentionPrefixKind::Capability => Self::Capability,
            core::MentionPrefixKind::Skill => Self::Skill,
            core::MentionPrefixKind::App => Self::App,
            core::MentionPrefixKind::Window => Self::Window,
            core::MentionPrefixKind::File => Self::File,
            core::MentionPrefixKind::Thread => Self::Thread,
            core::MentionPrefixKind::Tab => Self::Tab,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerSurface {
    Thread,
    SideChat,
    NewTask,
    BotChat,
}

impl From<FfiComposerSurface> for core::ComposerSurface {
    fn from(v: FfiComposerSurface) -> Self {
        match v {
            FfiComposerSurface::Thread => Self::Thread,
            FfiComposerSurface::SideChat => Self::SideChat,
            FfiComposerSurface::NewTask => Self::NewTask,
            FfiComposerSurface::BotChat => Self::BotChat,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiParsedMentionQuery {
    pub prefix: Option<FfiCanonicalMentionPrefix>,
    pub query: String,
    pub raw_query: String,
}

impl From<core::ParsedMentionQuery> for FfiParsedMentionQuery {
    fn from(v: core::ParsedMentionQuery) -> Self {
        Self {
            prefix: v.prefix.map(Into::into),
            query: v.query,
            raw_query: v.raw_query,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCanonicalTriggerMatch {
    pub kind: FfiCanonicalTriggerKind,
    pub query: String,
    pub raw_query: String,
    pub mention_prefix: Option<FfiCanonicalMentionPrefix>,
    pub at_message_start: bool,
    pub range_start_utf8: u32,
    pub range_end_utf8: u32,
    pub range_start_utf16: u32,
    pub range_end_utf16: u32,
}

impl From<core::ComposerTriggerMatch> for FfiCanonicalTriggerMatch {
    fn from(v: core::ComposerTriggerMatch) -> Self {
        Self {
            kind: v.kind.into(),
            query: v.query,
            raw_query: v.raw_query,
            mention_prefix: v.mention_prefix.map(Into::into),
            at_message_start: v.at_message_start,
            range_start_utf8: v.range_start_utf8,
            range_end_utf8: v.range_end_utf8,
            range_start_utf16: v.range_start_utf16,
            range_end_utf16: v.range_end_utf16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCanonicalTokenReplacement {
    pub text: String,
    pub cursor_utf16: u32,
}

impl From<core::TokenReplacement> for FfiCanonicalTokenReplacement {
    fn from(v: core::TokenReplacement) -> Self {
        Self {
            text: v.text,
            cursor_utf16: v.cursor_utf16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMentionCategoryItem {
    pub id: String,
    pub prefix: FfiCanonicalMentionPrefix,
    pub insert_prefix: String,
    pub label: String,
    pub description: String,
}

impl From<core::MentionCategoryItem> for FfiMentionCategoryItem {
    fn from(v: core::MentionCategoryItem) -> Self {
        Self {
            id: v.id,
            prefix: v.prefix.into(),
            insert_prefix: v.insert_prefix,
            label: v.label,
            description: v.description,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProviderSlashCommandInput {
    pub name: String,
    pub description: String,
}

impl From<FfiProviderSlashCommandInput> for core::ProviderSlashCommandInput {
    fn from(v: FfiProviderSlashCommandInput) -> Self {
        Self {
            name: v.name,
            description: v.description,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSlashSkillInput {
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub aliases: Vec<String>,
}

impl From<FfiSlashSkillInput> for core::SlashSkillInput {
    fn from(v: FfiSlashSkillInput) -> Self {
        Self {
            name: v.name,
            display_name: v.display_name,
            description: v.description,
            aliases: v.aliases,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSlashMenuRanking {
    pub commands: Vec<u32>,
    pub skills: Vec<u32>,
}

impl From<core::SlashMenuRanking> for FfiSlashMenuRanking {
    fn from(v: core::SlashMenuRanking) -> Self {
        Self {
            commands: v.commands,
            skills: v.skills,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerSlashContext {
    pub surface: FfiComposerSurface,
    pub has_thread: bool,
    pub at_message_start: bool,
    pub can_open_model: bool,
    pub can_open_status: bool,
    pub offers_board: bool,
    pub allow_interaction_mode: bool,
    pub provider_offers_plan: bool,
    pub offers_side_chat: bool,
    pub offers_fork: bool,
    pub reserves_fork: bool,
    pub offers_clear: bool,
    pub offers_usage_limits: bool,
    pub has_compactable_conversation: bool,
    pub provider_driver: Option<String>,
    pub provider_commands: Vec<FfiProviderSlashCommandInput>,
    pub skills: Vec<FfiSlashSkillInput>,
}

impl From<FfiComposerSlashContext> for core::ComposerSlashContext {
    fn from(v: FfiComposerSlashContext) -> Self {
        Self {
            surface: v.surface.into(),
            has_thread: v.has_thread,
            at_message_start: v.at_message_start,
            can_open_model: v.can_open_model,
            can_open_status: v.can_open_status,
            offers_board: v.offers_board,
            allow_interaction_mode: v.allow_interaction_mode,
            provider_offers_plan: v.provider_offers_plan,
            offers_side_chat: v.offers_side_chat,
            offers_fork: v.offers_fork,
            reserves_fork: v.reserves_fork,
            offers_clear: v.offers_clear,
            offers_usage_limits: v.offers_usage_limits,
            has_compactable_conversation: v.has_compactable_conversation,
            provider_driver: v.provider_driver,
            provider_commands: v.provider_commands.into_iter().map(Into::into).collect(),
            skills: v.skills.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerSlashActionKind {
    OpenModelPicker,
    OpenStatus,
    OpenBoard,
    SetPlanMode,
    SetDefaultMode,
    Fork,
    Clear,
    OpenUsageLimits,
    InsertText,
    InsertSkill,
}

impl From<core::ComposerSlashActionKind> for FfiComposerSlashActionKind {
    fn from(v: core::ComposerSlashActionKind) -> Self {
        match v {
            core::ComposerSlashActionKind::OpenModelPicker => Self::OpenModelPicker,
            core::ComposerSlashActionKind::OpenStatus => Self::OpenStatus,
            core::ComposerSlashActionKind::OpenBoard => Self::OpenBoard,
            core::ComposerSlashActionKind::SetPlanMode => Self::SetPlanMode,
            core::ComposerSlashActionKind::SetDefaultMode => Self::SetDefaultMode,
            core::ComposerSlashActionKind::Fork => Self::Fork,
            core::ComposerSlashActionKind::Clear => Self::Clear,
            core::ComposerSlashActionKind::OpenUsageLimits => Self::OpenUsageLimits,
            core::ComposerSlashActionKind::InsertText => Self::InsertText,
            core::ComposerSlashActionKind::InsertSkill => Self::InsertSkill,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerSlashMenuItem {
    pub id: String,
    pub section: String,
    pub name: String,
    pub label: String,
    pub description: String,
    pub action: FfiComposerSlashActionKind,
    pub insert_text: Option<String>,
    pub is_provider_command: bool,
}

impl From<core::ComposerSlashMenuItem> for FfiComposerSlashMenuItem {
    fn from(v: core::ComposerSlashMenuItem) -> Self {
        Self {
            id: v.id,
            section: v.section,
            name: v.name,
            label: v.label,
            description: v.description,
            action: v.action.into(),
            insert_text: v.insert_text,
            is_provider_command: v.is_provider_command,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerSlashRoute {
    PassThrough {
        text: String,
    },
    OpenSideChat {
        prompt: String,
    },
    OpenModelPicker {
        query: String,
    },
    OpenStatus,
    OpenBoard,
    SetPlanMode,
    SetDefaultMode,
    ForkThread,
    ClearSession,
    OpenUsageLimits,
    ProviderCommand {
        name: String,
        args: String,
        raw_text: String,
    },
}

impl From<core::ComposerSlashRoute> for FfiComposerSlashRoute {
    fn from(v: core::ComposerSlashRoute) -> Self {
        match v {
            core::ComposerSlashRoute::PassThrough { text } => Self::PassThrough { text },
            core::ComposerSlashRoute::OpenSideChat { prompt } => Self::OpenSideChat { prompt },
            core::ComposerSlashRoute::OpenModelPicker { query } => Self::OpenModelPicker { query },
            core::ComposerSlashRoute::OpenStatus => Self::OpenStatus,
            core::ComposerSlashRoute::OpenBoard => Self::OpenBoard,
            core::ComposerSlashRoute::SetPlanMode => Self::SetPlanMode,
            core::ComposerSlashRoute::SetDefaultMode => Self::SetDefaultMode,
            core::ComposerSlashRoute::ForkThread => Self::ForkThread,
            core::ComposerSlashRoute::ClearSession => Self::ClearSession,
            core::ComposerSlashRoute::OpenUsageLimits => Self::OpenUsageLimits,
            core::ComposerSlashRoute::ProviderCommand {
                name,
                args,
                raw_text,
            } => Self::ProviderCommand {
                name,
                args,
                raw_text,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerCapabilityKind {
    Browser,
    ComputerUse,
    Phone,
}

impl From<core::ComposerCapabilityKind> for FfiComposerCapabilityKind {
    fn from(v: core::ComposerCapabilityKind) -> Self {
        match v {
            core::ComposerCapabilityKind::Browser => Self::Browser,
            core::ComposerCapabilityKind::ComputerUse => Self::ComputerUse,
            core::ComposerCapabilityKind::Phone => Self::Phone,
        }
    }
}

impl From<FfiComposerCapabilityKind> for core::ComposerCapabilityKind {
    fn from(v: FfiComposerCapabilityKind) -> Self {
        match v {
            FfiComposerCapabilityKind::Browser => Self::Browser,
            FfiComposerCapabilityKind::ComputerUse => Self::ComputerUse,
            FfiComposerCapabilityKind::Phone => Self::Phone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerSendPath {
    SendInput,
    StartThread,
    CreateSideChat,
    GoatBotSend,
    RewindBranch,
}

impl From<FfiComposerSendPath> for core::ComposerSendPath {
    fn from(v: FfiComposerSendPath) -> Self {
        match v {
            FfiComposerSendPath::SendInput => Self::SendInput,
            FfiComposerSendPath::StartThread => Self::StartThread,
            FfiComposerSendPath::CreateSideChat => Self::CreateSideChat,
            FfiComposerSendPath::GoatBotSend => Self::GoatBotSend,
            FfiComposerSendPath::RewindBranch => Self::RewindBranch,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerContextRecordKind {
    Tab,
    App,
    Window,
    Thread,
    Bot,
}

impl From<FfiComposerContextRecordKind> for core::ComposerContextRecordKind {
    fn from(v: FfiComposerContextRecordKind) -> Self {
        match v {
            FfiComposerContextRecordKind::Tab => Self::Tab,
            FfiComposerContextRecordKind::App => Self::App,
            FfiComposerContextRecordKind::Window => Self::Window,
            FfiComposerContextRecordKind::Thread => Self::Thread,
            FfiComposerContextRecordKind::Bot => Self::Bot,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerContextRecordInput {
    pub kind: FfiComposerContextRecordKind,
    pub mention_id: String,
    pub primary_id: String,
    pub secondary_id: Option<String>,
    pub label: Option<String>,
    pub secondary_label: Option<String>,
    pub url: Option<String>,
    pub browser_instance_id: Option<String>,
    pub machine_node_id: Option<String>,
    pub machine_name: Option<String>,
    pub always_attach: bool,
    /// The bot whose own chat this thread is, when it was picked as a bot.
    #[uniffi(default = None)]
    pub bot_id: Option<String>,
    /// That bot's name when it was picked.
    #[uniffi(default = None)]
    pub bot_name: Option<String>,
}

impl From<core::ComposerContextRecordKind> for FfiComposerContextRecordKind {
    fn from(v: core::ComposerContextRecordKind) -> Self {
        match v {
            core::ComposerContextRecordKind::Tab => Self::Tab,
            core::ComposerContextRecordKind::App => Self::App,
            core::ComposerContextRecordKind::Window => Self::Window,
            core::ComposerContextRecordKind::Thread => Self::Thread,
            core::ComposerContextRecordKind::Bot => Self::Bot,
        }
    }
}

impl From<core::ComposerContextRecordInput> for FfiComposerContextRecordInput {
    fn from(v: core::ComposerContextRecordInput) -> Self {
        Self {
            kind: v.kind.into(),
            mention_id: v.mention_id,
            primary_id: v.primary_id,
            secondary_id: v.secondary_id,
            label: v.label,
            secondary_label: v.secondary_label,
            url: v.url,
            browser_instance_id: v.browser_instance_id,
            machine_node_id: v.machine_node_id,
            machine_name: v.machine_name,
            always_attach: v.always_attach,
            bot_id: v.bot_id,
            bot_name: v.bot_name,
        }
    }
}

impl From<FfiComposerContextRecordInput> for core::ComposerContextRecordInput {
    fn from(v: FfiComposerContextRecordInput) -> Self {
        Self {
            kind: v.kind.into(),
            mention_id: v.mention_id,
            primary_id: v.primary_id,
            secondary_id: v.secondary_id,
            label: v.label,
            secondary_label: v.secondary_label,
            url: v.url,
            browser_instance_id: v.browser_instance_id,
            machine_node_id: v.machine_node_id,
            machine_name: v.machine_name,
            always_attach: v.always_attach,
            bot_id: v.bot_id,
            bot_name: v.bot_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerSendSerializeOptions {
    pub structured_records: bool,
    /// Leaves `goat-thread://` links in the text as written, next to their records (new-task and bot sends).
    #[uniffi(default = false)]
    pub keep_thread_links: bool,
    /// The machine the message goes to. Threads on it are local there and name no machine.
    #[uniffi(default = None)]
    pub target_environment_id: Option<String>,
}

impl From<FfiComposerSendSerializeOptions> for core::ComposerSendSerializeOptions {
    fn from(v: FfiComposerSendSerializeOptions) -> Self {
        Self {
            structured_records: v.structured_records,
            keep_thread_links: v.keep_thread_links,
            target_environment_id: v.target_environment_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error, uniffi::Error)]
pub enum FfiComposerContextError {
    #[error("too many context records ({count} exceeds maximum {max})")]
    TooManyRecords { count: u32, max: u32 },
    #[error("multiple bot target records in one message (at most one allowed)")]
    MultipleBotTargets,
    #[error("invalid context record `{field}`: {reason}")]
    InvalidField { field: String, reason: String },
    #[error("internal panic contained at FFI boundary")]
    InternalError,
}

impl From<core::ComposerContextError> for FfiComposerContextError {
    fn from(v: core::ComposerContextError) -> Self {
        match v {
            core::ComposerContextError::TooManyRecords { count, max } => Self::TooManyRecords {
                count: count as u32,
                max: max as u32,
            },
            core::ComposerContextError::MultipleBotTargets => Self::MultipleBotTargets,
            core::ComposerContextError::InvalidField { field, reason } => {
                Self::InvalidField { field, reason }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPreparedComposerMessage {
    pub text: String,
    pub context_records_json: String,
    pub context_record_count: u32,
    pub capabilities: Vec<FfiComposerCapabilityKind>,
    pub has_remote_thread_context: bool,
    pub remote_thread_machine_names: Vec<String>,
    pub bot_target_id: Option<String>,
    pub stripped_record_count: u32,
}

impl From<core::PreparedComposerMessage> for FfiPreparedComposerMessage {
    fn from(v: core::PreparedComposerMessage) -> Self {
        Self {
            text: v.text,
            context_records_json: v.context_records_json,
            context_record_count: v.context_record_count,
            capabilities: v.capabilities.into_iter().map(Into::into).collect(),
            has_remote_thread_context: v.has_remote_thread_context,
            remote_thread_machine_names: v.remote_thread_machine_names,
            bot_target_id: v.bot_target_id,
            stripped_record_count: v.stripped_record_count,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiExtractedGoatContext {
    pub text: String,
    pub capabilities: Vec<FfiComposerCapabilityKind>,
}

impl From<core::ExtractedGoatContext> for FfiExtractedGoatContext {
    fn from(v: core::ExtractedGoatContext) -> Self {
        Self {
            text: v.text,
            capabilities: v.capabilities.into_iter().map(Into::into).collect(),
        }
    }
}

/// One extra field a composer row is searched by, with its weight.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiWeightedSearchField {
    pub text: String,
    pub weight: f64,
}

impl From<FfiWeightedSearchField> for core::WeightedSearchField {
    fn from(v: FfiWeightedSearchField) -> Self {
        Self {
            text: v.text,
            weight: v.weight,
        }
    }
}

/// One row to rank for a composer trigger.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiComposerRankCandidate {
    pub id: String,
    pub primary: String,
    #[uniffi(default = [])]
    pub aliases: Vec<String>,
    #[uniffi(default = [])]
    pub secondary: Vec<FfiWeightedSearchField>,
    /// Points added to `100 * match`: the kind's prior plus any recency or use bonus.
    #[uniffi(default = 0.0)]
    pub prior: f64,
    /// Orders equal scores. Without it `primary` does.
    #[uniffi(default = None)]
    pub sort_key: Option<String>,
}

impl From<FfiComposerRankCandidate> for core::ComposerRankCandidate {
    fn from(v: FfiComposerRankCandidate) -> Self {
        Self {
            id: v.id,
            primary: v.primary,
            aliases: v.aliases,
            secondary: v.secondary.into_iter().map(Into::into).collect(),
            prior: v.prior,
            sort_key: v.sort_key,
        }
    }
}

/// A row that matched, with its place in the input.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiComposerRankedCandidate {
    pub id: String,
    pub index: u32,
    pub score: f64,
}

impl From<core::ComposerRankedCandidate> for FfiComposerRankedCandidate {
    fn from(v: core::ComposerRankedCandidate) -> Self {
        Self {
            id: v.id,
            index: v.index,
            score: v.score,
        }
    }
}
