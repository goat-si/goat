//! What the broker reports: connected profiles, errors, events and the heartbeat of one session.

use super::*;

/// Public snapshot of one connected Chrome profile session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedProfileInfo {
    pub profile_key: String,
    pub profile_label: String,
    pub instance_id: String,
    pub extension_id: String,
    pub extension_version: String,
    pub browser_family: String,
    pub chrome_version: String,
    pub negotiated_capabilities: Vec<String>,
    pub file_scheme_access: Option<bool>,
    pub attached_tabs: Vec<i64>,
}

/// Structured broker errors with wire-compatible refusal codes.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ChromeBridgeError {
    #[error("chrome extension is not connected")]
    ExtensionNotConnected,
    #[error("multiple chrome profiles connected; specify a profile")]
    ProfileSelectionRequired { profiles: Vec<ConnectedProfileInfo> },
    #[error("requested chrome profile '{0}' is not connected")]
    ProfileNotFound(String),
    #[error("bridge request timed out")]
    Timeout,
    #[error("bridge connection disconnected")]
    Disconnected,
    #[error("remote bridge error ({code}): {message}")]
    Remote {
        code: String,
        cdp_code: Option<i64>,
        message: String,
        nothing_sent: bool,
        next_step: Option<String>,
    },
    #[error("framing error: {0}")]
    Framing(String),
    #[error("startup error: {0}")]
    Startup(String),
}

impl ChromeBridgeError {
    pub fn wire_code(&self) -> &str {
        match self {
            Self::ExtensionNotConnected | Self::ProfileNotFound(_) => "extension_not_connected",
            Self::ProfileSelectionRequired { .. } => "profile_selection_required",
            Self::Timeout => "timeout",
            Self::Disconnected => "disconnected",
            Self::Remote { code, .. } => code.as_str(),
            Self::Framing(_) => "invalid_frame",
            Self::Startup(_) => "startup_error",
        }
    }
}

/// Detach reason surfaced by the Chrome MV3 extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChromeDetachReason {
    CanceledByUser,
    ReplacedWithDevtools,
    TargetClosed,
    TransportLost,
}

/// Inbound unsolicited events emitted by connected Chrome extension profiles.
#[derive(Debug, Clone)]
pub enum ChromeBridgeEvent {
    ProfileConnected(ConnectedProfileInfo),
    ProfileDisconnected {
        profile_key: String,
        reason: String,
    },
    CdpEvent {
        profile_key: String,
        tab_id: i64,
        session_id: Option<String>,
        method: String,
        params: Value,
    },
    CdpDetach {
        profile_key: String,
        tab_id: i64,
        reason: ChromeDetachReason,
    },
    HumanYield {
        profile_key: String,
        tab_id: i64,
        reason: String,
        at_ms: u64,
    },
    HumanResume {
        profile_key: String,
        tab_id: i64,
    },
    DownloadEvent {
        profile_key: String,
        tab_id: Option<i64>,
        download_id: String,
        filename: String,
        state: String,
        mime: Option<String>,
        total_bytes: Option<u64>,
    },
    TabUpdated {
        profile_key: String,
        tab_id: i64,
        url: Option<String>,
        title: Option<String>,
        status: Option<String>,
        discarded: bool,
        /// None when the browser did not say.
        minimized: Option<bool>,
        sensitive: bool,
    },
    TabRemoved {
        profile_key: String,
        tab_id: i64,
    },
    ActiveTabChanged {
        profile_key: String,
        tab_id: i64,
        window_id: i64,
        url: Option<String>,
        status: Option<String>,
        sensitive: bool,
        incognito: bool,
    },
}

/// Deterministic wall-clock heartbeat tracker with OS sleep/wake jump grace.
#[derive(Debug, Clone)]
pub struct HeartbeatTracker {
    last_pong_wall_ms: u64,
    last_tick_wall_ms: u64,
    grace_until_wall_ms: u64,
}

impl HeartbeatTracker {
    pub fn new(now_ms: u64) -> Self {
        Self {
            last_pong_wall_ms: now_ms,
            last_tick_wall_ms: now_ms,
            grace_until_wall_ms: 0,
        }
    }

    /// Record a received `pong` (or any inbound traffic proving liveness).
    pub fn record_activity(&mut self, now_ms: u64) {
        self.last_pong_wall_ms = now_ms;
        self.last_tick_wall_ms = now_ms;
        self.grace_until_wall_ms = 0;
    }

    /// Evaluate liveness at `now_ms`. Returns `true` if alive, `false` if timed out.
    pub fn check_liveness(&mut self, now_ms: u64) -> bool {
        let wall_delta = now_ms.saturating_sub(self.last_tick_wall_ms);
        self.last_tick_wall_ms = now_ms;
        if wall_delta > SLEEP_WAKE_JUMP_THRESHOLD_MS {
            let candidate_grace = now_ms.saturating_add(SLEEP_WAKE_GRACE_MS);
            if candidate_grace > self.grace_until_wall_ms {
                self.grace_until_wall_ms = candidate_grace;
            }
            return true;
        }
        if now_ms < self.grace_until_wall_ms {
            return true;
        }
        now_ms.saturating_sub(self.last_pong_wall_ms) <= HEARTBEAT_TIMEOUT_MS
    }
}
