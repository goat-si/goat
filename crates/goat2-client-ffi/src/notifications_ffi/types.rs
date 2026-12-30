use std::fmt;

use goat2_client_core::notifications::{
    CanonicalPushRoute, DismissDirective, IncomingNotification, LiveActivityInput,
    NormalizedPushNotification, NotificationActionKind, NotificationCategory, NotificationDecision,
    NotificationDecisionReason, NotificationError, NotificationSource, NotificationTap,
    ProjectedLiveActivity, ProjectedNotification, PushDetails, PushPlatform, PushRegistrationKey,
    PushRegistrationRecord, RegisterPushInput, TapRouteOutcome,
};

use crate::core_platform_ffi::{FfiDeepLinkTarget, FfiNotificationPrivacyMode};

/// Error surface for `M1-G` notification coordination FFI calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiNotificationError {
    #[error("invalid notification payload: {reason}")]
    InvalidPayload { reason: String },
    #[error("push registration failed: {reason}")]
    RegistrationFailed { reason: String },
    #[error("notification coordinator lock poisoned; rebuild handle")]
    Poisoned,
    #[error("internal notification coordinator error: {reason}")]
    Internal { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPushPlatform {
    Apns,
    Fcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotificationActionKind {
    Display,
    SuppressFatigue,
    DismissExisting,
    UpdateLiveActivity,
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotificationCategory {
    NeedsApproval,
    BotReply,
    TurnCompleted,
    TurnFailed,
    SystemAlert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotificationSource {
    LocalSocket,
    RemotePush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiNotificationDecisionReason {
    DeliverNormal,
    UrgentApprovalExempt,
    DuplicateEvent,
    CoalesceWindow,
    StaleDismissSequence,
    DismissMatched,
    LiveActivityUpdated,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPushRegistrationKey {
    pub device_id: String,
    pub bundle_id: String,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRegisterPushInput {
    pub device_id: String,
    pub bundle_id: String,
    pub platform: FfiPushPlatform,
    pub push_token: String,
    pub aps_environment: Option<String>,
    pub app_version: Option<String>,
    pub notifications_enabled: bool,
    pub updated_at_ms: u64,
}

impl fmt::Debug for FfiRegisterPushInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiRegisterPushInput")
            .field("device_id", &self.device_id)
            .field("bundle_id", &self.bundle_id)
            .field("platform", &self.platform)
            .field("push_token", &"[REDACTED]")
            .field("aps_environment", &self.aps_environment)
            .field("app_version", &self.app_version)
            .field("notifications_enabled", &self.notifications_enabled)
            .field("updated_at_ms", &self.updated_at_ms)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPushRegistrationRecord {
    pub key: FfiPushRegistrationKey,
    pub platform: FfiPushPlatform,
    pub push_token: String,
    pub aps_environment: Option<String>,
    pub app_version: Option<String>,
    pub notifications_enabled: bool,
    pub updated_at_ms: u64,
    pub generation: u64,
}

impl fmt::Debug for FfiPushRegistrationRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiPushRegistrationRecord")
            .field("key", &self.key)
            .field("platform", &self.platform)
            .field("push_token", &"[REDACTED]")
            .field("aps_environment", &self.aps_environment)
            .field("app_version", &self.app_version)
            .field("notifications_enabled", &self.notifications_enabled)
            .field("updated_at_ms", &self.updated_at_ms)
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPushRegistrationOutcome {
    pub record: FfiPushRegistrationRecord,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiIncomingNotification {
    pub event_id: String,
    pub source: FfiNotificationSource,
    pub category: FfiNotificationCategory,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub raw_title: Option<String>,
    pub raw_subtitle: Option<String>,
    pub raw_body: Option<String>,
    pub badge_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedNotification {
    pub event_id: String,
    pub category: FfiNotificationCategory,
    pub privacy_mode: FfiNotificationPrivacyMode,
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub badge_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNotificationDecision {
    pub action: FfiNotificationActionKind,
    pub reason: FfiNotificationDecisionReason,
    pub projected: Option<FfiProjectedNotification>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDismissDirective {
    pub event_id: String,
    pub environment_id: String,
    pub thread_id: String,
    pub request_id: Option<String>,
    pub sequence: u64,
    pub badge_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveActivityInput {
    pub active_count: u32,
    pub phase: String,
    pub raw_project_title: Option<String>,
    pub raw_thread_title: Option<String>,
    pub raw_status_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedLiveActivity {
    pub privacy_mode: FfiNotificationPrivacyMode,
    pub title: String,
    pub subtitle: String,
    pub active_count: u32,
    pub phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveActivityDecision {
    pub action: FfiNotificationActionKind,
    pub projected: FfiProjectedLiveActivity,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNotificationTap {
    pub notification_id: String,
    pub category: FfiNotificationCategory,
    pub environment_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTapRouteOutcome {
    Routed { target: FfiDeepLinkTarget },
    DeferredCatalogNotReady,
    Duplicate,
}

impl From<TapRouteOutcome> for FfiTapRouteOutcome {
    fn from(value: TapRouteOutcome) -> Self {
        match value {
            TapRouteOutcome::Routed { target } => Self::Routed {
                target: target.into(),
            },
            TapRouteOutcome::DeferredCatalogNotReady => Self::DeferredCatalogNotReady,
            TapRouteOutcome::Duplicate => Self::Duplicate,
        }
    }
}

impl From<NotificationError> for FfiNotificationError {
    fn from(error: NotificationError) -> Self {
        match error {
            NotificationError::InvalidPayload { reason } => Self::InvalidPayload { reason },
            NotificationError::RegistrationFailed { reason } => Self::RegistrationFailed { reason },
            NotificationError::Contract(err) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<PushPlatform> for FfiPushPlatform {
    fn from(value: PushPlatform) -> Self {
        match value {
            PushPlatform::Apns => Self::Apns,
            PushPlatform::Fcm => Self::Fcm,
        }
    }
}

impl From<FfiPushPlatform> for PushPlatform {
    fn from(value: FfiPushPlatform) -> Self {
        match value {
            FfiPushPlatform::Apns => Self::Apns,
            FfiPushPlatform::Fcm => Self::Fcm,
        }
    }
}

impl From<NotificationActionKind> for FfiNotificationActionKind {
    fn from(value: NotificationActionKind) -> Self {
        match value {
            NotificationActionKind::Display => Self::Display,
            NotificationActionKind::SuppressFatigue => Self::SuppressFatigue,
            NotificationActionKind::DismissExisting => Self::DismissExisting,
            NotificationActionKind::UpdateLiveActivity => Self::UpdateLiveActivity,
            NotificationActionKind::Ignore => Self::Ignore,
        }
    }
}

impl From<NotificationCategory> for FfiNotificationCategory {
    fn from(value: NotificationCategory) -> Self {
        match value {
            NotificationCategory::NeedsApproval => Self::NeedsApproval,
            NotificationCategory::BotReply => Self::BotReply,
            NotificationCategory::TurnCompleted => Self::TurnCompleted,
            NotificationCategory::TurnFailed => Self::TurnFailed,
            NotificationCategory::SystemAlert => Self::SystemAlert,
        }
    }
}

impl From<FfiNotificationCategory> for NotificationCategory {
    fn from(value: FfiNotificationCategory) -> Self {
        match value {
            FfiNotificationCategory::NeedsApproval => Self::NeedsApproval,
            FfiNotificationCategory::BotReply => Self::BotReply,
            FfiNotificationCategory::TurnCompleted => Self::TurnCompleted,
            FfiNotificationCategory::TurnFailed => Self::TurnFailed,
            FfiNotificationCategory::SystemAlert => Self::SystemAlert,
        }
    }
}

impl From<FfiNotificationSource> for NotificationSource {
    fn from(value: FfiNotificationSource) -> Self {
        match value {
            FfiNotificationSource::LocalSocket => Self::LocalSocket,
            FfiNotificationSource::RemotePush => Self::RemotePush,
        }
    }
}

impl From<NotificationDecisionReason> for FfiNotificationDecisionReason {
    fn from(value: NotificationDecisionReason) -> Self {
        match value {
            NotificationDecisionReason::DeliverNormal => Self::DeliverNormal,
            NotificationDecisionReason::UrgentApprovalExempt => Self::UrgentApprovalExempt,
            NotificationDecisionReason::DuplicateEvent => Self::DuplicateEvent,
            NotificationDecisionReason::CoalesceWindow => Self::CoalesceWindow,
            NotificationDecisionReason::StaleDismissSequence => Self::StaleDismissSequence,
            NotificationDecisionReason::DismissMatched => Self::DismissMatched,
            NotificationDecisionReason::LiveActivityUpdated => Self::LiveActivityUpdated,
        }
    }
}

impl From<PushRegistrationKey> for FfiPushRegistrationKey {
    fn from(value: PushRegistrationKey) -> Self {
        Self {
            device_id: value.device_id,
            bundle_id: value.bundle_id,
        }
    }
}

impl From<FfiRegisterPushInput> for RegisterPushInput {
    fn from(value: FfiRegisterPushInput) -> Self {
        Self {
            device_id: value.device_id,
            bundle_id: value.bundle_id,
            platform: value.platform.into(),
            push_token: value.push_token,
            aps_environment: value.aps_environment,
            app_version: value.app_version,
            notifications_enabled: value.notifications_enabled,
            updated_at_ms: value.updated_at_ms,
        }
    }
}

impl From<PushRegistrationRecord> for FfiPushRegistrationRecord {
    fn from(value: PushRegistrationRecord) -> Self {
        Self {
            key: value.key.into(),
            platform: value.platform.into(),
            push_token: value.push_token,
            aps_environment: value.aps_environment,
            app_version: value.app_version,
            notifications_enabled: value.notifications_enabled,
            updated_at_ms: value.updated_at_ms,
            generation: value.generation,
        }
    }
}

impl From<FfiIncomingNotification> for IncomingNotification {
    fn from(value: FfiIncomingNotification) -> Self {
        Self {
            event_id: value.event_id,
            source: value.source.into(),
            category: value.category.into(),
            environment_id: value.environment_id,
            thread_id: value.thread_id,
            bot_id: value.bot_id,
            request_id: value.request_id,
            raw_title: value.raw_title,
            raw_subtitle: value.raw_subtitle,
            raw_body: value.raw_body,
            badge_count: value.badge_count,
        }
    }
}

impl From<ProjectedNotification> for FfiProjectedNotification {
    fn from(value: ProjectedNotification) -> Self {
        Self {
            event_id: value.event_id,
            category: value.category.into(),
            privacy_mode: value.privacy_mode.into(),
            title: value.title,
            subtitle: value.subtitle,
            body: value.body,
            environment_id: value.environment_id,
            thread_id: value.thread_id,
            bot_id: value.bot_id,
            request_id: value.request_id,
            badge_count: value.badge_count,
        }
    }
}

impl From<NotificationDecision> for FfiNotificationDecision {
    fn from(value: NotificationDecision) -> Self {
        Self {
            action: value.action.into(),
            reason: value.reason.into(),
            projected: value.projected.map(Into::into),
        }
    }
}

impl From<FfiDismissDirective> for DismissDirective {
    fn from(value: FfiDismissDirective) -> Self {
        Self {
            event_id: value.event_id,
            environment_id: value.environment_id,
            thread_id: value.thread_id,
            request_id: value.request_id,
            sequence: value.sequence,
            badge_count: value.badge_count,
        }
    }
}

impl From<FfiLiveActivityInput> for LiveActivityInput {
    fn from(value: FfiLiveActivityInput) -> Self {
        Self {
            active_count: value.active_count,
            phase: value.phase,
            raw_project_title: value.raw_project_title,
            raw_thread_title: value.raw_thread_title,
            raw_status_detail: value.raw_status_detail,
        }
    }
}

impl From<ProjectedLiveActivity> for FfiProjectedLiveActivity {
    fn from(value: ProjectedLiveActivity) -> Self {
        Self {
            privacy_mode: value.privacy_mode.into(),
            title: value.title,
            subtitle: value.subtitle,
            active_count: value.active_count,
            phase: value.phase,
        }
    }
}

impl From<FfiNotificationTap> for NotificationTap {
    fn from(value: FfiNotificationTap) -> Self {
        Self {
            notification_id: value.notification_id,
            category: value.category.into(),
            environment_id: value.environment_id,
            thread_id: value.thread_id,
            bot_id: value.bot_id,
            request_id: value.request_id,
        }
    }
}

/// Canonical push notification & deep-link route exported across UniFFI for iOS & Android.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCanonicalPushRoute {
    Thread {
        environment_id: Option<String>,
        machine_id: Option<String>,
        thread_id: String,
        message_id: Option<String>,
    },
    Bot {
        environment_id: Option<String>,
        machine_id: Option<String>,
        bot_id: Option<String>,
        thread_id: Option<String>,
    },
    Decision {
        environment_id: Option<String>,
        machine_id: Option<String>,
        decision_id: Option<String>,
        request_id: Option<String>,
        thread_id: Option<String>,
    },
    Handoff {
        environment_id: Option<String>,
        machine_id: Option<String>,
        handoff_id: Option<String>,
        thread_id: Option<String>,
    },
    PullRequest {
        environment_id: Option<String>,
        machine_id: Option<String>,
        repository: Option<String>,
        number: Option<u64>,
        host: Option<String>,
        thread_id: Option<String>,
    },
    Artifact {
        environment_id: Option<String>,
        machine_id: Option<String>,
        artifact_id: String,
        thread_id: Option<String>,
    },
    Inbox {
        environment_id: Option<String>,
        machine_id: Option<String>,
        filter: Option<String>,
    },
    Pairing {
        invite_code: Option<String>,
        relay_hint: Option<String>,
    },
    Settings {
        section: Option<String>,
    },
    /// A page only the app knows: path and query, without the scheme.
    Page {
        address: String,
    },
    SilentDismiss {
        environment_id: Option<String>,
        machine_id: Option<String>,
        thread_id: Option<String>,
        request_id: Option<String>,
        badge_count: Option<u32>,
    },
    Ignore {
        reason: String,
    },
}

/// Complete normalized push notification metadata + canonical route across UniFFI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNormalizedPushNotification {
    pub platform: Option<FfiPushPlatform>,
    pub event_id: Option<String>,
    pub kind: Option<String>,
    pub environment_id: Option<String>,
    pub machine_id: Option<String>,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    pub badge_count: Option<u32>,
    pub route: FfiCanonicalPushRoute,
    pub canonical_path: Option<String>,
    pub details: FfiPushDetails,
}

/// What else a push says about the page it opens. A value the app cannot use is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiPushDetails {
    pub explicit_url: Option<String>,
    pub project_id: Option<String>,
    pub version: Option<u64>,
    pub machine_label: Option<String>,
    pub show_actions: bool,
    pub navigation_url: Option<String>,
    pub preview: Option<String>,
}

impl From<PushDetails> for FfiPushDetails {
    fn from(value: PushDetails) -> Self {
        Self {
            explicit_url: value.explicit_url,
            project_id: value.project_id,
            version: value.version,
            machine_label: value.machine_label,
            show_actions: value.show_actions,
            navigation_url: value.navigation_url,
            preview: value.preview,
        }
    }
}

impl From<CanonicalPushRoute> for FfiCanonicalPushRoute {
    fn from(value: CanonicalPushRoute) -> Self {
        match value {
            CanonicalPushRoute::Thread {
                environment_id,
                machine_id,
                thread_id,
                message_id,
            } => Self::Thread {
                environment_id,
                machine_id,
                thread_id,
                message_id,
            },
            CanonicalPushRoute::Bot {
                environment_id,
                machine_id,
                bot_id,
                thread_id,
            } => Self::Bot {
                environment_id,
                machine_id,
                bot_id,
                thread_id,
            },
            CanonicalPushRoute::Decision {
                environment_id,
                machine_id,
                decision_id,
                request_id,
                thread_id,
            } => Self::Decision {
                environment_id,
                machine_id,
                decision_id,
                request_id,
                thread_id,
            },
            CanonicalPushRoute::Handoff {
                environment_id,
                machine_id,
                handoff_id,
                thread_id,
            } => Self::Handoff {
                environment_id,
                machine_id,
                handoff_id,
                thread_id,
            },
            CanonicalPushRoute::PullRequest {
                environment_id,
                machine_id,
                repository,
                number,
                host,
                thread_id,
            } => Self::PullRequest {
                environment_id,
                machine_id,
                repository,
                number,
                host,
                thread_id,
            },
            CanonicalPushRoute::Artifact {
                environment_id,
                machine_id,
                artifact_id,
                thread_id,
            } => Self::Artifact {
                environment_id,
                machine_id,
                artifact_id,
                thread_id,
            },
            CanonicalPushRoute::Inbox {
                environment_id,
                machine_id,
                filter,
            } => Self::Inbox {
                environment_id,
                machine_id,
                filter,
            },
            CanonicalPushRoute::Pairing {
                invite_code,
                relay_hint,
            } => Self::Pairing {
                invite_code,
                relay_hint,
            },
            CanonicalPushRoute::Settings { section } => Self::Settings { section },
            CanonicalPushRoute::Page { address } => Self::Page { address },
            CanonicalPushRoute::SilentDismiss {
                environment_id,
                machine_id,
                thread_id,
                request_id,
                badge_count,
            } => Self::SilentDismiss {
                environment_id,
                machine_id,
                thread_id,
                request_id,
                badge_count,
            },
            CanonicalPushRoute::Ignore { reason } => Self::Ignore { reason },
        }
    }
}

impl From<NormalizedPushNotification> for FfiNormalizedPushNotification {
    fn from(value: NormalizedPushNotification) -> Self {
        Self {
            platform: value.platform.map(Into::into),
            event_id: value.event_id,
            kind: value.kind,
            environment_id: value.environment_id,
            machine_id: value.machine_id,
            thread_id: value.thread_id,
            bot_id: value.bot_id,
            request_id: value.request_id,
            badge_count: value.badge_count,
            route: value.route.into(),
            canonical_path: value.canonical_path,
            details: value.details.into(),
        }
    }
}
