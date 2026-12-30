use std::collections::BTreeMap;

use goat2_client_core::diagnostics::{DiagnosticEntry, DiagnosticSeverity, DiagnosticsError};
use goat2_client_core::links::{
    AppLink, AppLinkScheme, BlockedLinkReason, DeepLinkError, DeepLinkPrompt, DeepLinkTarget,
    DispatchOutcome, ParsedDeepLink, PendingNavigation, PendingNavigationSource,
    RefusedPromptReason,
};
use goat2_client_core::preferences::{
    AgentVisibilityScope, ClientPreferences, NotificationPrivacyMode, PreferencesError,
    ThemePreference,
};

use super::types::{
    FfiAgentVisibilityScope, FfiAppLink, FfiAppLinkScheme, FfiBlockedLinkReason,
    FfiClientPreferences, FfiCorePlatformError, FfiDeepLinkPrompt, FfiDeepLinkTarget,
    FfiDiagnosticEntry, FfiDiagnosticField, FfiDiagnosticSeverity, FfiDispatchOutcome,
    FfiNotificationPrivacyMode, FfiParsedDeepLink, FfiPendingNavigation,
    FfiPendingNavigationSource, FfiRefusedPromptReason, FfiThemePreference,
};

impl From<AppLinkScheme> for FfiAppLinkScheme {
    fn from(value: AppLinkScheme) -> Self {
        match value {
            AppLinkScheme::Goat2 => Self::Goat2,
            AppLinkScheme::Goat2Native => Self::Goat2Native,
            AppLinkScheme::Goat2NativeDev => Self::Goat2NativeDev,
            AppLinkScheme::HttpsUniversal => Self::HttpsUniversal,
            AppLinkScheme::Goat2Dev => Self::Goat2Dev,
            AppLinkScheme::Goat2Preview => Self::Goat2Preview,
        }
    }
}

impl From<BlockedLinkReason> for FfiBlockedLinkReason {
    fn from(value: BlockedLinkReason) -> Self {
        match value {
            BlockedLinkReason::ExternalApprovalForbidden => Self::ExternalApprovalForbidden,
            BlockedLinkReason::UnsupportedScheme => Self::UnsupportedScheme,
            BlockedLinkReason::MalformedTarget => Self::MalformedTarget,
            BlockedLinkReason::DangerousScheme => Self::DangerousScheme,
            BlockedLinkReason::UnsafeCharacters => Self::UnsafeCharacters,
            BlockedLinkReason::PathTraversal => Self::PathTraversal,
            BlockedLinkReason::UntrustedHost => Self::UntrustedHost,
        }
    }
}

impl From<DeepLinkTarget> for FfiDeepLinkTarget {
    fn from(value: DeepLinkTarget) -> Self {
        match value {
            DeepLinkTarget::Thread {
                environment_id,
                thread_id,
                message_id,
            } => Self::Thread {
                environment_id,
                thread_id,
                message_id,
            },
            DeepLinkTarget::Bot {
                environment_id,
                bot_id,
                task_id,
            } => Self::Bot {
                environment_id,
                bot_id,
                task_id,
            },
            DeepLinkTarget::Inbox {
                environment_id,
                filter,
            } => Self::Inbox {
                environment_id,
                filter,
            },
            DeepLinkTarget::Pairing {
                invite_code,
                relay_hint,
            } => Self::Pairing {
                invite_code,
                relay_hint,
            },
            DeepLinkTarget::Approval {
                environment_id,
                request_id,
                thread_id,
            } => Self::Approval {
                environment_id,
                request_id,
                thread_id,
            },
            DeepLinkTarget::PullRequest {
                environment_id,
                repository,
                number,
                host,
            } => Self::PullRequest {
                environment_id,
                repository,
                number,
                host,
            },
            DeepLinkTarget::Settings { section } => Self::Settings { section },
        }
    }
}

impl From<FfiDeepLinkTarget> for DeepLinkTarget {
    fn from(value: FfiDeepLinkTarget) -> Self {
        match value {
            FfiDeepLinkTarget::Thread {
                environment_id,
                thread_id,
                message_id,
            } => Self::Thread {
                environment_id,
                thread_id,
                message_id,
            },
            FfiDeepLinkTarget::Bot {
                environment_id,
                bot_id,
                task_id,
            } => Self::Bot {
                environment_id,
                bot_id,
                task_id,
            },
            FfiDeepLinkTarget::Inbox {
                environment_id,
                filter,
            } => Self::Inbox {
                environment_id,
                filter,
            },
            FfiDeepLinkTarget::Pairing {
                invite_code,
                relay_hint,
            } => Self::Pairing {
                invite_code,
                relay_hint,
            },
            FfiDeepLinkTarget::Approval {
                environment_id,
                request_id,
                thread_id,
            } => Self::Approval {
                environment_id,
                request_id,
                thread_id,
            },
            FfiDeepLinkTarget::PullRequest {
                environment_id,
                repository,
                number,
                host,
            } => Self::PullRequest {
                environment_id,
                repository,
                number,
                host,
            },
            FfiDeepLinkTarget::Settings { section } => Self::Settings { section },
        }
    }
}

impl From<DeepLinkPrompt> for FfiDeepLinkPrompt {
    fn from(value: DeepLinkPrompt) -> Self {
        match value {
            DeepLinkPrompt::Text {
                text,
                hidden_characters,
            } => Self::Text {
                text,
                hidden_characters,
            },
            DeepLinkPrompt::Refused { reason } => Self::Refused {
                reason: match reason {
                    RefusedPromptReason::TooLong => FfiRefusedPromptReason::TooLong,
                    RefusedPromptReason::OnlyHiddenCharacters => {
                        FfiRefusedPromptReason::OnlyHiddenCharacters
                    }
                },
            },
        }
    }
}

impl From<ParsedDeepLink> for FfiParsedDeepLink {
    fn from(value: ParsedDeepLink) -> Self {
        Self {
            scheme: value.scheme.into(),
            target: value.target.into(),
            prompt: value.prompt.map(Into::into),
        }
    }
}

impl From<AppLink> for FfiAppLink {
    fn from(value: AppLink) -> Self {
        Self {
            path: value.path,
            query: value.query,
            address: value.address,
            names_machine: value.names_machine,
            prompt: value.prompt.map(Into::into),
        }
    }
}

impl From<PendingNavigationSource> for FfiPendingNavigationSource {
    fn from(value: PendingNavigationSource) -> Self {
        match value {
            PendingNavigationSource::DeepLink => Self::DeepLink,
            PendingNavigationSource::PushTap => Self::PushTap,
        }
    }
}

impl From<PendingNavigation> for FfiPendingNavigation {
    fn from(value: PendingNavigation) -> Self {
        Self {
            source: value.source.into(),
            scheme: value.scheme.map(Into::into),
            target: value.target.into(),
            prompt: value.prompt.map(Into::into),
            received_at_ms: value.received_at_ms,
        }
    }
}

impl From<DispatchOutcome> for FfiDispatchOutcome {
    fn from(value: DispatchOutcome) -> Self {
        match value {
            DispatchOutcome::Immediate { navigation } => Self::Immediate {
                navigation: navigation.into(),
            },
            DispatchOutcome::Buffered { pending_count } => Self::Buffered { pending_count },
            DispatchOutcome::Deduplicated { pending_count } => Self::Deduplicated { pending_count },
        }
    }
}

impl From<ThemePreference> for FfiThemePreference {
    fn from(value: ThemePreference) -> Self {
        match value {
            ThemePreference::System => Self::System,
            ThemePreference::Light => Self::Light,
            ThemePreference::Dark => Self::Dark,
        }
    }
}

impl From<AgentVisibilityScope> for FfiAgentVisibilityScope {
    fn from(value: AgentVisibilityScope) -> Self {
        match value {
            AgentVisibilityScope::OwnedAgentsOnly => Self::OwnedAgentsOnly,
            AgentVisibilityScope::AllWorkspaceAgents => Self::AllWorkspaceAgents,
        }
    }
}

impl From<NotificationPrivacyMode> for FfiNotificationPrivacyMode {
    fn from(value: NotificationPrivacyMode) -> Self {
        match value {
            NotificationPrivacyMode::SafeGeneric => Self::SafeGeneric,
            NotificationPrivacyMode::FullPreview => Self::FullPreview,
        }
    }
}

impl From<FfiNotificationPrivacyMode> for NotificationPrivacyMode {
    fn from(value: FfiNotificationPrivacyMode) -> Self {
        match value {
            FfiNotificationPrivacyMode::SafeGeneric => Self::SafeGeneric,
            FfiNotificationPrivacyMode::FullPreview => Self::FullPreview,
        }
    }
}

impl From<ClientPreferences> for FfiClientPreferences {
    fn from(value: ClientPreferences) -> Self {
        Self {
            theme: value.theme.into(),
            agent_visibility: value.agent_visibility.into(),
            notification_privacy: value.notification_privacy.into(),
            compact_density: value.compact_density,
            haptics_enabled: value.haptics_enabled,
            active_machine_id: value.active_machine_id,
            live_activities_enabled: value.live_activities_enabled,
            sync_host_theme: value.sync_host_theme,
            locale: value.locale,
        }
    }
}

impl From<DiagnosticSeverity> for FfiDiagnosticSeverity {
    fn from(value: DiagnosticSeverity) -> Self {
        match value {
            DiagnosticSeverity::Debug => Self::Debug,
            DiagnosticSeverity::Info => Self::Info,
            DiagnosticSeverity::Warn => Self::Warn,
            DiagnosticSeverity::Error => Self::Error,
        }
    }
}

impl From<FfiDiagnosticSeverity> for DiagnosticSeverity {
    fn from(value: FfiDiagnosticSeverity) -> Self {
        match value {
            FfiDiagnosticSeverity::Debug => Self::Debug,
            FfiDiagnosticSeverity::Info => Self::Info,
            FfiDiagnosticSeverity::Warn => Self::Warn,
            FfiDiagnosticSeverity::Error => Self::Error,
        }
    }
}

impl From<DiagnosticEntry> for FfiDiagnosticEntry {
    fn from(value: DiagnosticEntry) -> Self {
        Self {
            sequence: value.sequence,
            timestamp_ms: value.timestamp_ms,
            severity: value.severity.into(),
            component: value.component,
            message: value.message,
            fields: value
                .fields
                .into_iter()
                .map(|(key, value)| FfiDiagnosticField { key, value })
                .collect(),
        }
    }
}

pub(super) fn fields_to_map(fields: Vec<FfiDiagnosticField>) -> BTreeMap<String, String> {
    fields.into_iter().map(|f| (f.key, f.value)).collect()
}

impl From<DeepLinkError> for FfiCorePlatformError {
    fn from(error: DeepLinkError) -> Self {
        match error {
            DeepLinkError::Blocked { reason, detail } => Self::LinkBlocked {
                reason: reason.into(),
                detail,
            },
            DeepLinkError::Malformed { reason } => Self::LinkMalformed { reason },
            DeepLinkError::Contract(err) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<PreferencesError> for FfiCorePlatformError {
    fn from(error: PreferencesError) -> Self {
        match error {
            PreferencesError::InvalidPreference { key, reason } => {
                Self::InvalidPreference { key, reason }
            }
            PreferencesError::Contract(goat2_client_core::CoreContractError::InvalidJson {
                reason,
                ..
            }) => Self::InvalidJson { reason },
            PreferencesError::Contract(
                goat2_client_core::CoreContractError::CapacityExceeded { resource, limit },
            ) => Self::CapacityExceeded { resource, limit },
            PreferencesError::Contract(err) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<DiagnosticsError> for FfiCorePlatformError {
    fn from(error: DiagnosticsError) -> Self {
        match error {
            DiagnosticsError::ExportFailed { reason } => Self::DiagnosticsExportFailed { reason },
            DiagnosticsError::Contract(err) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}
