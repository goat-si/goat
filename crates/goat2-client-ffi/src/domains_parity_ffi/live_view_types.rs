//! UniFFI value records, enums, and conversions for the `live_view` parity facade.

use goat2_client_core::domains::live_view::{
    ControlLease, ControlLeaseHolder, LiveViewAccessMode, LiveViewChange, LiveViewChangeBatch,
    LiveViewFrameTelemetryInput, LiveViewSession, LiveViewSessionStatus, LiveViewTargetKind,
    LiveViewTelemetry, PrivacyCurtainReason, PrivacyCurtainState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiLiveViewTargetKind {
    BrowserTab,
    DesktopApp,
    PhoneDevice,
}

impl From<FfiLiveViewTargetKind> for LiveViewTargetKind {
    fn from(v: FfiLiveViewTargetKind) -> Self {
        match v {
            FfiLiveViewTargetKind::BrowserTab => Self::BrowserTab,
            FfiLiveViewTargetKind::DesktopApp => Self::DesktopApp,
            FfiLiveViewTargetKind::PhoneDevice => Self::PhoneDevice,
        }
    }
}

impl From<LiveViewTargetKind> for FfiLiveViewTargetKind {
    fn from(v: LiveViewTargetKind) -> Self {
        match v {
            LiveViewTargetKind::BrowserTab => Self::BrowserTab,
            LiveViewTargetKind::DesktopApp => Self::DesktopApp,
            LiveViewTargetKind::PhoneDevice => Self::PhoneDevice,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiLiveViewAccessMode {
    Off,
    ViewOnly,
    Control,
}

impl From<FfiLiveViewAccessMode> for LiveViewAccessMode {
    fn from(v: FfiLiveViewAccessMode) -> Self {
        match v {
            FfiLiveViewAccessMode::Off => Self::Off,
            FfiLiveViewAccessMode::ViewOnly => Self::ViewOnly,
            FfiLiveViewAccessMode::Control => Self::Control,
        }
    }
}

impl From<LiveViewAccessMode> for FfiLiveViewAccessMode {
    fn from(v: LiveViewAccessMode) -> Self {
        match v {
            LiveViewAccessMode::Off => Self::Off,
            LiveViewAccessMode::ViewOnly => Self::ViewOnly,
            LiveViewAccessMode::Control => Self::Control,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiLiveViewSessionStatus {
    Connecting,
    Streaming,
    Paused,
    Stopped,
    Error,
}

impl From<FfiLiveViewSessionStatus> for LiveViewSessionStatus {
    fn from(v: FfiLiveViewSessionStatus) -> Self {
        match v {
            FfiLiveViewSessionStatus::Connecting => Self::Connecting,
            FfiLiveViewSessionStatus::Streaming => Self::Streaming,
            FfiLiveViewSessionStatus::Paused => Self::Paused,
            FfiLiveViewSessionStatus::Stopped => Self::Stopped,
            FfiLiveViewSessionStatus::Error => Self::Error,
        }
    }
}

impl From<LiveViewSessionStatus> for FfiLiveViewSessionStatus {
    fn from(v: LiveViewSessionStatus) -> Self {
        match v {
            LiveViewSessionStatus::Connecting => Self::Connecting,
            LiveViewSessionStatus::Streaming => Self::Streaming,
            LiveViewSessionStatus::Paused => Self::Paused,
            LiveViewSessionStatus::Stopped => Self::Stopped,
            LiveViewSessionStatus::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiPrivacyCurtainReason {
    AwaitingVerification,
    SecureField,
    ScreenLocked,
    PrivateWindow,
    AppNotApproved,
    PermissionMissing,
    AccessOff,
    AuthWall,
    Captcha,
    Unknown,
}

impl From<FfiPrivacyCurtainReason> for PrivacyCurtainReason {
    fn from(v: FfiPrivacyCurtainReason) -> Self {
        match v {
            FfiPrivacyCurtainReason::AwaitingVerification => Self::AwaitingVerification,
            FfiPrivacyCurtainReason::SecureField => Self::SecureField,
            FfiPrivacyCurtainReason::ScreenLocked => Self::ScreenLocked,
            FfiPrivacyCurtainReason::PrivateWindow => Self::PrivateWindow,
            FfiPrivacyCurtainReason::AppNotApproved => Self::AppNotApproved,
            FfiPrivacyCurtainReason::PermissionMissing => Self::PermissionMissing,
            FfiPrivacyCurtainReason::AccessOff => Self::AccessOff,
            FfiPrivacyCurtainReason::AuthWall => Self::AuthWall,
            FfiPrivacyCurtainReason::Captcha => Self::Captcha,
            FfiPrivacyCurtainReason::Unknown => Self::Unknown,
        }
    }
}

impl From<PrivacyCurtainReason> for FfiPrivacyCurtainReason {
    fn from(v: PrivacyCurtainReason) -> Self {
        match v {
            PrivacyCurtainReason::AwaitingVerification => Self::AwaitingVerification,
            PrivacyCurtainReason::SecureField => Self::SecureField,
            PrivacyCurtainReason::ScreenLocked => Self::ScreenLocked,
            PrivacyCurtainReason::PrivateWindow => Self::PrivateWindow,
            PrivacyCurtainReason::AppNotApproved => Self::AppNotApproved,
            PrivacyCurtainReason::PermissionMissing => Self::PermissionMissing,
            PrivacyCurtainReason::AccessOff => Self::AccessOff,
            PrivacyCurtainReason::AuthWall => Self::AuthWall,
            PrivacyCurtainReason::Captcha => Self::Captcha,
            PrivacyCurtainReason::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiPrivacyCurtainState {
    Clear,
    Engaged { reason: FfiPrivacyCurtainReason },
}

impl From<FfiPrivacyCurtainState> for PrivacyCurtainState {
    fn from(v: FfiPrivacyCurtainState) -> Self {
        match v {
            FfiPrivacyCurtainState::Clear => Self::Clear,
            FfiPrivacyCurtainState::Engaged { reason } => Self::Engaged {
                reason: reason.into(),
            },
        }
    }
}

impl From<PrivacyCurtainState> for FfiPrivacyCurtainState {
    fn from(v: PrivacyCurtainState) -> Self {
        match v {
            PrivacyCurtainState::Clear => Self::Clear,
            PrivacyCurtainState::Engaged { reason } => Self::Engaged {
                reason: reason.into(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiControlLeaseHolder {
    None,
    Agent,
    LocalOperator,
    RemoteViewer,
}

impl From<FfiControlLeaseHolder> for ControlLeaseHolder {
    fn from(v: FfiControlLeaseHolder) -> Self {
        match v {
            FfiControlLeaseHolder::None => Self::None,
            FfiControlLeaseHolder::Agent => Self::Agent,
            FfiControlLeaseHolder::LocalOperator => Self::LocalOperator,
            FfiControlLeaseHolder::RemoteViewer => Self::RemoteViewer,
        }
    }
}

impl From<ControlLeaseHolder> for FfiControlLeaseHolder {
    fn from(v: ControlLeaseHolder) -> Self {
        match v {
            ControlLeaseHolder::None => Self::None,
            ControlLeaseHolder::Agent => Self::Agent,
            ControlLeaseHolder::LocalOperator => Self::LocalOperator,
            ControlLeaseHolder::RemoteViewer => Self::RemoteViewer,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiControlLease {
    pub holder: FfiControlLeaseHolder,
    pub lease_id: Option<String>,
    pub granted_at_ms: u64,
    pub expires_at_ms: u64,
}

impl From<FfiControlLease> for ControlLease {
    fn from(v: FfiControlLease) -> Self {
        Self {
            holder: v.holder.into(),
            lease_id: v.lease_id,
            granted_at_ms: v.granted_at_ms,
            expires_at_ms: v.expires_at_ms,
        }
    }
}

impl From<ControlLease> for FfiControlLease {
    fn from(v: ControlLease) -> Self {
        Self {
            holder: v.holder.into(),
            lease_id: v.lease_id,
            granted_at_ms: v.granted_at_ms,
            expires_at_ms: v.expires_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveViewTelemetry {
    pub frame_width: u32,
    pub frame_height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub last_frame_seq: u64,
    pub frames_received: u64,
    pub frames_dropped: u64,
    pub estimated_fps_x10: u32,
    pub last_frame_age_ms: u64,
    pub last_frame_at_ms: u64,
    pub frame_redacted: bool,
}

impl From<LiveViewTelemetry> for FfiLiveViewTelemetry {
    fn from(v: LiveViewTelemetry) -> Self {
        Self {
            frame_width: v.frame_width,
            frame_height: v.frame_height,
            viewport_width: v.viewport_width,
            viewport_height: v.viewport_height,
            last_frame_seq: v.last_frame_seq,
            frames_received: v.frames_received,
            frames_dropped: v.frames_dropped,
            estimated_fps_x10: v.estimated_fps_x10,
            last_frame_age_ms: v.last_frame_age_ms,
            last_frame_at_ms: v.last_frame_at_ms,
            frame_redacted: v.frame_redacted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveViewFrameTelemetryInput {
    pub seq: u64,
    pub frame_width: u32,
    pub frame_height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub captured_at_ms: u64,
    pub age_ms: u64,
    pub curtain_engaged: Option<bool>,
    pub curtain_reason: Option<FfiPrivacyCurtainReason>,
}

impl From<FfiLiveViewFrameTelemetryInput> for LiveViewFrameTelemetryInput {
    fn from(v: FfiLiveViewFrameTelemetryInput) -> Self {
        Self {
            seq: v.seq,
            frame_width: v.frame_width,
            frame_height: v.frame_height,
            viewport_width: v.viewport_width,
            viewport_height: v.viewport_height,
            captured_at_ms: v.captured_at_ms,
            age_ms: v.age_ms,
            curtain_engaged: v.curtain_engaged,
            curtain_reason: v.curtain_reason.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveViewSession {
    pub session_id: String,
    pub environment_id: String,
    pub target_kind: FfiLiveViewTargetKind,
    pub target_id: String,
    pub access_mode: FfiLiveViewAccessMode,
    pub status: FfiLiveViewSessionStatus,
    pub privacy_curtain: FfiPrivacyCurtainState,
    pub control_lease: FfiControlLease,
    pub telemetry: FfiLiveViewTelemetry,
}

impl From<LiveViewSession> for FfiLiveViewSession {
    fn from(v: LiveViewSession) -> Self {
        Self {
            session_id: v.session_id,
            environment_id: v.environment_id,
            target_kind: v.target_kind.into(),
            target_id: v.target_id,
            access_mode: v.access_mode.into(),
            status: v.status.into(),
            privacy_curtain: v.privacy_curtain.into(),
            control_lease: v.control_lease.into(),
            telemetry: v.telemetry.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLiveViewChange {
    SessionOpened {
        session_id: String,
        target_kind: FfiLiveViewTargetKind,
    },
    SessionStatusChanged {
        session_id: String,
        status: FfiLiveViewSessionStatus,
    },
    AccessModeChanged {
        session_id: String,
        mode: FfiLiveViewAccessMode,
    },
    PrivacyCurtainChanged {
        session_id: String,
        curtain: FfiPrivacyCurtainState,
    },
    ControlLeaseChanged {
        session_id: String,
        holder: FfiControlLeaseHolder,
        expires_at_ms: u64,
    },
    TelemetryUpdated {
        session_id: String,
        last_frame_seq: u64,
        estimated_fps_x10: u32,
        frame_redacted: bool,
    },
    SessionClosed {
        session_id: String,
    },
}

impl From<LiveViewChange> for FfiLiveViewChange {
    fn from(v: LiveViewChange) -> Self {
        match v {
            LiveViewChange::SessionOpened {
                session_id,
                target_kind,
            } => Self::SessionOpened {
                session_id,
                target_kind: target_kind.into(),
            },
            LiveViewChange::SessionStatusChanged { session_id, status } => {
                Self::SessionStatusChanged {
                    session_id,
                    status: status.into(),
                }
            }
            LiveViewChange::AccessModeChanged { session_id, mode } => Self::AccessModeChanged {
                session_id,
                mode: mode.into(),
            },
            LiveViewChange::PrivacyCurtainChanged {
                session_id,
                curtain,
            } => Self::PrivacyCurtainChanged {
                session_id,
                curtain: curtain.into(),
            },
            LiveViewChange::ControlLeaseChanged {
                session_id,
                holder,
                expires_at_ms,
            } => Self::ControlLeaseChanged {
                session_id,
                holder: holder.into(),
                expires_at_ms,
            },
            LiveViewChange::TelemetryUpdated {
                session_id,
                last_frame_seq,
                estimated_fps_x10,
                frame_redacted,
            } => Self::TelemetryUpdated {
                session_id,
                last_frame_seq,
                estimated_fps_x10,
                frame_redacted,
            },
            LiveViewChange::SessionClosed { session_id } => Self::SessionClosed { session_id },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveViewChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiLiveViewChange>,
    pub has_more: bool,
}

impl From<LiveViewChangeBatch> for FfiLiveViewChangeBatch {
    fn from(v: LiveViewChangeBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
        }
    }
}
