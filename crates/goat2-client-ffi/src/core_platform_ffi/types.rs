use std::collections::HashMap;

/// Unified error surface for `M1-G` core platform FFI handles.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiCorePlatformError {
    #[error("deep link blocked ({reason:?}): {detail}")]
    LinkBlocked {
        reason: FfiBlockedLinkReason,
        detail: String,
    },
    #[error("malformed deep link: {reason}")]
    LinkMalformed { reason: String },
    #[error("invalid preference `{key}`: {reason}")]
    InvalidPreference { key: String, reason: String },
    #[error("diagnostic export failed: {reason}")]
    DiagnosticsExportFailed { reason: String },
    #[error("invalid JSON: {reason}")]
    InvalidJson { reason: String },
    #[error("capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error("platform handle lock poisoned; rebuild handle")]
    Poisoned,
    #[error("internal core platform error: {reason}")]
    Internal { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAppLinkScheme {
    Goat2,
    Goat2Native,
    Goat2NativeDev,
    HttpsUniversal,
    Goat2Dev,
    Goat2Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiBlockedLinkReason {
    ExternalApprovalForbidden,
    UnsupportedScheme,
    MalformedTarget,
    DangerousScheme,
    UnsafeCharacters,
    PathTraversal,
    UntrustedHost,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeepLinkTarget {
    Thread {
        environment_id: String,
        thread_id: String,
        message_id: Option<String>,
    },
    Bot {
        environment_id: Option<String>,
        bot_id: Option<String>,
        task_id: Option<String>,
    },
    Inbox {
        environment_id: Option<String>,
        filter: Option<String>,
    },
    Pairing {
        invite_code: Option<String>,
        relay_hint: Option<String>,
    },
    Approval {
        environment_id: String,
        request_id: String,
        thread_id: Option<String>,
    },
    PullRequest {
        environment_id: String,
        repository: String,
        number: u64,
        host: Option<String>,
    },
    Settings {
        section: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRefusedPromptReason {
    TooLong,
    OnlyHiddenCharacters,
}

/// The `?prompt=` of a thread link: a composer draft for the person to review, never sent on its own.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeepLinkPrompt {
    Text {
        text: String,
        hidden_characters: u32,
    },
    /// Open the thread and say why its prompt was dropped.
    Refused { reason: FfiRefusedPromptReason },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiParsedDeepLink {
    pub scheme: FfiAppLinkScheme,
    pub target: FfiDeepLinkTarget,
    pub prompt: Option<FfiDeepLinkPrompt>,
}

/// A link that passed every check, for the route table of the app ([goat2_client_core::links::AppLink]).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAppLink {
    /// Decoded, never empty. An empty segment matches no route.
    pub path: Vec<String>,
    pub query: HashMap<String, String>,
    /// Path and query as written, for the same link under another scheme.
    pub address: String,
    pub names_machine: bool,
    pub prompt: Option<FfiDeepLinkPrompt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPendingNavigationSource {
    DeepLink,
    PushTap,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPendingNavigation {
    pub source: FfiPendingNavigationSource,
    pub scheme: Option<FfiAppLinkScheme>,
    pub target: FfiDeepLinkTarget,
    pub prompt: Option<FfiDeepLinkPrompt>,
    pub received_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDispatchOutcome {
    Immediate { navigation: FfiPendingNavigation },
    Buffered { pending_count: u32 },
    Deduplicated { pending_count: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThemePreference {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAgentVisibilityScope {
    OwnedAgentsOnly,
    AllWorkspaceAgents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotificationPrivacyMode {
    SafeGeneric,
    FullPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiClientPreferences {
    pub theme: FfiThemePreference,
    pub agent_visibility: FfiAgentVisibilityScope,
    pub notification_privacy: FfiNotificationPrivacyMode,
    pub compact_density: bool,
    pub haptics_enabled: bool,
    pub active_machine_id: Option<String>,
    pub live_activities_enabled: bool,
    pub sync_host_theme: bool,
    pub locale: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDiagnosticSeverity {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiagnosticField {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiagnosticEntry {
    pub sequence: u64,
    pub timestamp_ms: u64,
    pub severity: FfiDiagnosticSeverity,
    pub component: String,
    pub message: String,
    pub fields: Vec<FfiDiagnosticField>,
}
