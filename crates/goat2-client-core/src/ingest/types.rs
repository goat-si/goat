//! Owned, flat, UniFFI-ready types for the exhaustive 87-`HostFrame` router.

use goat2_contracts::MachineRef;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// High-level mobile client subsystem responsible for handling a routed `HostFrame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostFrameDomain {
    Projects,
    ThreadGroups,
    ExternalJobs,
    Providers,
    Inbox,
    Attention,
    Settings,
    Cards,
    Handshake,
    ThreadStream,
    ThreadLifecycle,
    ThreadMeta,
    BrowserOverlay,
    History,
    ProjectClones,
    StorageCleanup,
    Artifacts,
    Fleet,
    FleetUsage,
    Memory,
    Usage,
    HostStatus,
    Phones,
    Notifications,
    Vcs,
    Checkpoints,
    Protocol,
    Bots,
    Proactive,
    Terminal,
    Workspace,
    ScreenRelay,
    PullRequests,
    ComputerUse,
    ClientPreferences,
    LiveView,
    Board,
}

/// Exhaustive 1:1 discriminant for every variant of [`goat2_contracts::subscribe::HostFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostFrameRouteKind {
    // host_frame_cards_threads.rs (29 variants)
    Projects,
    ThreadGroups,
    ExternalJobs,
    Providers,
    Inbox,
    Attention,
    Settings,
    CardsReset,
    CardChanged,
    CardPage,
    GroupRollups,
    CardsChanged,
    CardRemoved,
    CardsCaughtUp,
    MeshHello,
    PhoneHello,
    ThreadReset,
    ThreadEvent,
    ThreadEventBatch,
    ThreadUsage,
    PromptSuggestion,
    ThreadLiveWork,
    ThreadCaughtUp,
    BrowserTabOwner,
    BrowserTabOwnersCaughtUp,
    AgentCursor,
    ItemStarted,
    TextAppend,
    Page,
    ThreadFindMatches,
    HistoryBackfill,
    // host_frame_status.rs (19 variants)
    ProjectClones,
    StorageCleanupReport,
    StorageCleanupRun,
    ArtifactUpdated,
    Fleet,
    FleetSummary,
    FleetDelta,
    FleetUsage,
    FleetUsageDelta,
    MemoryStatus,
    Usage,
    HostStatus,
    Phones,
    PhonePairing,
    PhonePairingEnded,
    PhoneInviteEnded,
    MachineCheckCode,
    MachineCheckEnded,
    NotificationDismissed,
    TemporaryWebSessionAlert,
    PhoneAlert,
    PushSealKey,
    // host_frame_vcs_runtime.rs (38 variants)
    VcsCommits,
    VcsDiff,
    VcsPatch,
    VcsDiffFileContents,
    CheckpointRestore,
    CheckpointRedo,
    GitActionProgress,
    Error,
    Ping,
    ClientPong,
    CommandResult,
    BotChanged,
    BotRemoved,
    BotWorkChanged,
    ProactiveChanged,
    TerminalOutput,
    TerminalExited,
    TerminalResized,
    TerminalStatus,
    TerminalResume,
    WorkspaceWatching,
    WorkspaceChanged,
    ScreenTabRequest,
    ScreenBrowserPolicy,
    ScreenTabCancel,
    ShowPermissionGuide,
    ClosePermissionGuide,
    PullRequestChanged,
    VcsStatusChanged,
    VcsBranchChanged,
    PullRequestRefreshes,
    ComputerUseState,
    AppearanceUpdated,
    KeybindingsUpdated,
    SignInChanged,
    PreviewFrame,
    LiveViewControlChanged,
    LiveViewRemoteChanged,
    BoardUpdate,
}

/// All canonical [`HostFrameRouteKind`] variants in contract declaration order.
pub const ALL_HOST_FRAME_ROUTE_KINDS: [HostFrameRouteKind; 92] = [
    HostFrameRouteKind::Projects,
    HostFrameRouteKind::ThreadGroups,
    HostFrameRouteKind::ExternalJobs,
    HostFrameRouteKind::Providers,
    HostFrameRouteKind::Inbox,
    HostFrameRouteKind::Attention,
    HostFrameRouteKind::Settings,
    HostFrameRouteKind::CardsReset,
    HostFrameRouteKind::CardChanged,
    HostFrameRouteKind::CardPage,
    HostFrameRouteKind::GroupRollups,
    HostFrameRouteKind::CardsChanged,
    HostFrameRouteKind::CardRemoved,
    HostFrameRouteKind::CardsCaughtUp,
    HostFrameRouteKind::MeshHello,
    HostFrameRouteKind::PhoneHello,
    HostFrameRouteKind::ThreadReset,
    HostFrameRouteKind::ThreadEvent,
    HostFrameRouteKind::ThreadEventBatch,
    HostFrameRouteKind::ThreadUsage,
    HostFrameRouteKind::PromptSuggestion,
    HostFrameRouteKind::ThreadLiveWork,
    HostFrameRouteKind::ThreadCaughtUp,
    HostFrameRouteKind::BrowserTabOwner,
    HostFrameRouteKind::BrowserTabOwnersCaughtUp,
    HostFrameRouteKind::AgentCursor,
    HostFrameRouteKind::ItemStarted,
    HostFrameRouteKind::TextAppend,
    HostFrameRouteKind::Page,
    HostFrameRouteKind::ThreadFindMatches,
    HostFrameRouteKind::HistoryBackfill,
    HostFrameRouteKind::ProjectClones,
    HostFrameRouteKind::StorageCleanupReport,
    HostFrameRouteKind::StorageCleanupRun,
    HostFrameRouteKind::ArtifactUpdated,
    HostFrameRouteKind::Fleet,
    HostFrameRouteKind::FleetSummary,
    HostFrameRouteKind::FleetDelta,
    HostFrameRouteKind::FleetUsage,
    HostFrameRouteKind::FleetUsageDelta,
    HostFrameRouteKind::MemoryStatus,
    HostFrameRouteKind::Usage,
    HostFrameRouteKind::HostStatus,
    HostFrameRouteKind::Phones,
    HostFrameRouteKind::PhonePairing,
    HostFrameRouteKind::PhonePairingEnded,
    HostFrameRouteKind::PhoneInviteEnded,
    HostFrameRouteKind::MachineCheckCode,
    HostFrameRouteKind::MachineCheckEnded,
    HostFrameRouteKind::NotificationDismissed,
    HostFrameRouteKind::TemporaryWebSessionAlert,
    HostFrameRouteKind::PhoneAlert,
    HostFrameRouteKind::PushSealKey,
    HostFrameRouteKind::VcsCommits,
    HostFrameRouteKind::VcsDiff,
    HostFrameRouteKind::VcsPatch,
    HostFrameRouteKind::VcsDiffFileContents,
    HostFrameRouteKind::CheckpointRestore,
    HostFrameRouteKind::CheckpointRedo,
    HostFrameRouteKind::GitActionProgress,
    HostFrameRouteKind::Error,
    HostFrameRouteKind::Ping,
    HostFrameRouteKind::ClientPong,
    HostFrameRouteKind::CommandResult,
    HostFrameRouteKind::BotChanged,
    HostFrameRouteKind::BotRemoved,
    HostFrameRouteKind::BotWorkChanged,
    HostFrameRouteKind::ProactiveChanged,
    HostFrameRouteKind::TerminalOutput,
    HostFrameRouteKind::TerminalExited,
    HostFrameRouteKind::TerminalResized,
    HostFrameRouteKind::TerminalStatus,
    HostFrameRouteKind::TerminalResume,
    HostFrameRouteKind::WorkspaceWatching,
    HostFrameRouteKind::WorkspaceChanged,
    HostFrameRouteKind::ScreenTabRequest,
    HostFrameRouteKind::ScreenBrowserPolicy,
    HostFrameRouteKind::ScreenTabCancel,
    HostFrameRouteKind::ShowPermissionGuide,
    HostFrameRouteKind::ClosePermissionGuide,
    HostFrameRouteKind::PullRequestChanged,
    HostFrameRouteKind::VcsStatusChanged,
    HostFrameRouteKind::VcsBranchChanged,
    HostFrameRouteKind::PullRequestRefreshes,
    HostFrameRouteKind::ComputerUseState,
    HostFrameRouteKind::AppearanceUpdated,
    HostFrameRouteKind::KeybindingsUpdated,
    HostFrameRouteKind::SignInChanged,
    HostFrameRouteKind::PreviewFrame,
    HostFrameRouteKind::LiveViewControlChanged,
    HostFrameRouteKind::LiveViewRemoteChanged,
    HostFrameRouteKind::BoardUpdate,
];

impl HostFrameRouteKind {
    /// Exact `snake_case` wire `"type"` tag serialized by `goat2_contracts::subscribe::HostFrame`.
    pub const fn wire_type(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::ThreadGroups => "thread_groups",
            Self::ExternalJobs => "external_jobs",
            Self::Providers => "providers",
            Self::Inbox => "inbox",
            Self::Attention => "attention",
            Self::Settings => "settings",
            Self::CardsReset => "cards_reset",
            Self::CardChanged => "card_changed",
            Self::CardPage => "card_page",
            Self::GroupRollups => "group_rollups",
            Self::CardsChanged => "cards_changed",
            Self::CardRemoved => "card_removed",
            Self::CardsCaughtUp => "cards_caught_up",
            Self::MeshHello => "mesh_hello",
            Self::PhoneHello => "phone_hello",
            Self::ThreadReset => "thread_reset",
            Self::ThreadEvent => "thread_event",
            Self::ThreadEventBatch => "thread_event_batch",
            Self::ThreadUsage => "thread_usage",
            Self::PromptSuggestion => "prompt_suggestion",
            Self::ThreadLiveWork => "thread_live_work",
            Self::ThreadCaughtUp => "thread_caught_up",
            Self::BrowserTabOwner => "browser_tab_owner",
            Self::BrowserTabOwnersCaughtUp => "browser_tab_owners_caught_up",
            Self::AgentCursor => "agent_cursor",
            Self::ItemStarted => "item_started",
            Self::TextAppend => "text_append",
            Self::Page => "page",
            Self::ThreadFindMatches => "thread_find_matches",
            Self::HistoryBackfill => "history_backfill",
            Self::ProjectClones => "project_clones",
            Self::StorageCleanupReport => "storage_cleanup_report",
            Self::StorageCleanupRun => "storage_cleanup_run",
            Self::ArtifactUpdated => "artifact_updated",
            Self::Fleet => "fleet",
            Self::FleetSummary => "fleet_summary",
            Self::FleetDelta => "fleet_delta",
            Self::FleetUsage => "fleet_usage",
            Self::FleetUsageDelta => "fleet_usage_delta",
            Self::MemoryStatus => "memory_status",
            Self::Usage => "usage",
            Self::HostStatus => "host_status",
            Self::Phones => "phones",
            Self::PhonePairing => "phone_pairing",
            Self::PhonePairingEnded => "phone_pairing_ended",
            Self::PhoneInviteEnded => "phone_invite_ended",
            Self::MachineCheckCode => "machine_check_code",
            Self::MachineCheckEnded => "machine_check_ended",
            Self::NotificationDismissed => "notification_dismissed",
            Self::TemporaryWebSessionAlert => "temporary_web_session_alert",
            Self::PhoneAlert => "phone_alert",
            Self::PushSealKey => "push_seal_key",
            Self::VcsCommits => "vcs_commits",
            Self::VcsDiff => "vcs_diff",
            Self::VcsPatch => "vcs_patch",
            Self::VcsDiffFileContents => "vcs_diff_file_contents",
            Self::CheckpointRestore => "checkpoint_restore",
            Self::CheckpointRedo => "checkpoint_redo",
            Self::GitActionProgress => "git_action_progress",
            Self::Error => "error",
            Self::Ping => "ping",
            Self::ClientPong => "client_pong",
            Self::CommandResult => "command_result",
            Self::BotChanged => "bot_changed",
            Self::BotRemoved => "bot_removed",
            Self::BotWorkChanged => "bot_work_changed",
            Self::ProactiveChanged => "proactive_changed",
            Self::TerminalOutput => "terminal_output",
            Self::TerminalExited => "terminal_exited",
            Self::TerminalResized => "terminal_resized",
            Self::TerminalStatus => "terminal_status",
            Self::TerminalResume => "terminal_resume",
            Self::WorkspaceWatching => "workspace_watching",
            Self::WorkspaceChanged => "workspace_changed",
            Self::ScreenTabRequest => "screen_tab_request",
            Self::ScreenBrowserPolicy => "screen_browser_policy",
            Self::ScreenTabCancel => "screen_tab_cancel",
            Self::ShowPermissionGuide => "show_permission_guide",
            Self::ClosePermissionGuide => "close_permission_guide",
            Self::PullRequestChanged => "pull_request_changed",
            Self::VcsStatusChanged => "vcs_status_changed",
            Self::VcsBranchChanged => "vcs_branch_changed",
            Self::PullRequestRefreshes => "pull_request_refreshes",
            Self::ComputerUseState => "computer_use_state",
            Self::AppearanceUpdated => "appearance_updated",
            Self::KeybindingsUpdated => "keybindings_updated",
            Self::SignInChanged => "sign_in_changed",
            Self::PreviewFrame => "preview_frame",
            Self::LiveViewControlChanged => "live_view_control_changed",
            Self::LiveViewRemoteChanged => "live_view_remote_changed",
            Self::BoardUpdate => "board_update",
        }
    }

    /// Subsystem domain owning this frame kind.
    pub const fn domain(self) -> HostFrameDomain {
        match self {
            Self::Projects => HostFrameDomain::Projects,
            Self::ThreadGroups => HostFrameDomain::ThreadGroups,
            Self::ExternalJobs => HostFrameDomain::ExternalJobs,
            Self::Providers => HostFrameDomain::Providers,
            Self::Inbox => HostFrameDomain::Inbox,
            Self::Attention => HostFrameDomain::Attention,
            Self::Settings => HostFrameDomain::Settings,
            Self::CardsReset
            | Self::CardChanged
            | Self::CardPage
            | Self::GroupRollups
            | Self::CardsChanged
            | Self::CardRemoved
            | Self::CardsCaughtUp => HostFrameDomain::Cards,
            Self::MeshHello | Self::PhoneHello => HostFrameDomain::Handshake,
            Self::ItemStarted | Self::TextAppend => HostFrameDomain::ThreadStream,
            Self::ThreadReset
            | Self::ThreadEvent
            | Self::ThreadEventBatch
            | Self::ThreadCaughtUp => HostFrameDomain::ThreadLifecycle,
            Self::ThreadUsage
            | Self::PromptSuggestion
            | Self::ThreadLiveWork
            | Self::ThreadFindMatches => HostFrameDomain::ThreadMeta,
            Self::BrowserTabOwner | Self::BrowserTabOwnersCaughtUp | Self::AgentCursor => {
                HostFrameDomain::BrowserOverlay
            }
            Self::Page | Self::HistoryBackfill => HostFrameDomain::History,
            Self::ProjectClones => HostFrameDomain::ProjectClones,
            Self::StorageCleanupReport | Self::StorageCleanupRun => HostFrameDomain::StorageCleanup,
            Self::ArtifactUpdated => HostFrameDomain::Artifacts,
            Self::Fleet | Self::FleetSummary | Self::FleetDelta => HostFrameDomain::Fleet,
            Self::FleetUsage | Self::FleetUsageDelta => HostFrameDomain::FleetUsage,
            Self::MemoryStatus => HostFrameDomain::Memory,
            Self::Usage => HostFrameDomain::Usage,
            Self::HostStatus => HostFrameDomain::HostStatus,
            Self::Phones
            | Self::PhonePairing
            | Self::PhonePairingEnded
            | Self::PhoneInviteEnded
            | Self::MachineCheckCode
            | Self::MachineCheckEnded => HostFrameDomain::Phones,
            Self::NotificationDismissed
            | Self::TemporaryWebSessionAlert
            | Self::PhoneAlert
            | Self::PushSealKey => HostFrameDomain::Notifications,
            Self::VcsCommits
            | Self::VcsDiff
            | Self::VcsPatch
            | Self::VcsDiffFileContents
            | Self::GitActionProgress
            | Self::VcsStatusChanged
            | Self::VcsBranchChanged => HostFrameDomain::Vcs,
            Self::CheckpointRestore | Self::CheckpointRedo => HostFrameDomain::Checkpoints,
            Self::Error | Self::Ping | Self::ClientPong | Self::CommandResult => {
                HostFrameDomain::Protocol
            }
            Self::BotChanged | Self::BotRemoved | Self::BotWorkChanged => HostFrameDomain::Bots,
            Self::ProactiveChanged => HostFrameDomain::Proactive,
            Self::TerminalOutput
            | Self::TerminalExited
            | Self::TerminalResized
            | Self::TerminalStatus
            | Self::TerminalResume => HostFrameDomain::Terminal,
            Self::WorkspaceWatching | Self::WorkspaceChanged => HostFrameDomain::Workspace,
            Self::ScreenTabRequest
            | Self::ScreenBrowserPolicy
            | Self::ScreenTabCancel
            | Self::ShowPermissionGuide
            | Self::ClosePermissionGuide => HostFrameDomain::ScreenRelay,
            Self::PullRequestChanged | Self::PullRequestRefreshes => HostFrameDomain::PullRequests,
            Self::ComputerUseState => HostFrameDomain::ComputerUse,
            Self::AppearanceUpdated | Self::KeybindingsUpdated | Self::SignInChanged => {
                HostFrameDomain::ClientPreferences
            }
            Self::PreviewFrame | Self::LiveViewControlChanged | Self::LiveViewRemoteChanged => {
                HostFrameDomain::LiveView
            }
            Self::BoardUpdate => HostFrameDomain::Board,
        }
    }
}

/// Owned, flat, UniFFI-ready normalized event produced by the exhaustive 87-`HostFrame` router.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedHostFrame {
    pub kind: HostFrameRouteKind,
    pub domain: HostFrameDomain,
    pub wire_type: String,
    pub sub_id: Option<String>,
    pub req_id: Option<String>,
    pub machine_node_id: Option<String>,
    pub machine_name: Option<String>,
    pub thread_id: Option<String>,
    pub item_id: Option<String>,
    pub bot_id: Option<String>,
    pub board_id: Option<String>,
    pub terminal_id: Option<String>,
    pub cwd: Option<String>,
    pub sequence: Option<u64>,
    pub epoch: Option<String>,
    pub ok: Option<bool>,
    pub count: Option<u32>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub has_replay_gap: bool,
    /// Whether a `browser_tab_owners_caught_up` replay named every open tab, as the host sent it. `None` when the host left
    /// it out, and for every other frame. Only `Some(true)` allows removing a tab the replay did not name.
    #[serde(default)]
    pub tabs_complete: Option<bool>,
    pub requires_resync: bool,
    pub raw_json: String,
}

impl NormalizedHostFrame {
    pub(super) fn base(kind: HostFrameRouteKind, raw_json: &str) -> Self {
        Self {
            kind,
            domain: kind.domain(),
            wire_type: kind.wire_type().to_owned(),
            sub_id: None,
            req_id: None,
            machine_node_id: None,
            machine_name: None,
            thread_id: None,
            item_id: None,
            bot_id: None,
            board_id: None,
            terminal_id: None,
            cwd: None,
            sequence: None,
            epoch: None,
            ok: None,
            count: None,
            error_code: None,
            error_message: None,
            has_replay_gap: false,
            tabs_complete: None,
            requires_resync: false,
            raw_json: raw_json.to_owned(),
        }
    }

    pub(super) fn with_machine(mut self, machine: Option<&MachineRef>) -> Self {
        if let Some(m) = machine {
            self.machine_node_id = Some(m.node_id.clone());
            self.machine_name = Some(m.name.clone());
        }
        self
    }

    pub(super) fn with_sub_id(mut self, sub_id: &str) -> Self {
        self.sub_id = Some(sub_id.to_owned());
        self
    }

    pub(super) fn with_req_id(mut self, req_id: &str) -> Self {
        self.req_id = Some(req_id.to_owned());
        self
    }
}

/// Errors returned when decoding raw wire JSON into [`goat2_contracts::subscribe::HostFrame`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HostFrameParseError {
    #[error("host frame JSON input is empty")]
    EmptyInput,
    #[error("host frame is not valid JSON: {0}")]
    InvalidJson(String),
    #[error("host frame failed contract decode for type {wire_type:?}: {reason}")]
    ContractDecodeFailed {
        wire_type: Option<String>,
        reason: String,
    },
}
