//! Why a phone that connects by itself (the Android companion app) cannot be used right now.
//!
//! The codes and texts are fixed, so nothing the phone says reaches an agent or a log through them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where a refusal names its cause.
pub const DISCONNECT_DIAGNOSTICS_FIELD: &str = "disconnectDiagnostics";

/// One cause of a missing phone or a missing service on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisconnectCause {
    /// The connection ended without a word: network, battery saver, or the app was stopped.
    LinkDropped,
    /// The phone took no data for too long.
    LinkStalled,
    /// The phone stopped answering, although the connection was still there.
    HeartbeatLost,
    /// The phone sent something that is not the protocol.
    ProtocolError,
    /// The same phone connected again, and the newer connection took over.
    Replaced,
    /// This host ended the connection: device support off, or a shutdown.
    ClosedByHost,
    /// A person removed the pairing on this host.
    Unpaired,
    /// The person took the access back on the phone.
    RevokedOnPhone,
    /// The person switched the accessibility service off, or never switched it on.
    AccessibilityTurnedOff,
    /// Android unbound the accessibility service although it is switched on.
    AccessibilityUnbound,
    /// Android destroyed the accessibility service although it is switched on.
    AccessibilityDestroyed,
    /// The service is switched on, and Android has not started it since the app did.
    AccessibilityNotConnectedYet,
    NotificationAccessOff,
    NotificationListenerUnbound,
    /// The phone names a reason that this host does not know.
    Other,
}

impl DisconnectCause {
    pub const ALL: [Self; 15] = [
        Self::LinkDropped,
        Self::LinkStalled,
        Self::HeartbeatLost,
        Self::ProtocolError,
        Self::Replaced,
        Self::ClosedByHost,
        Self::Unpaired,
        Self::RevokedOnPhone,
        Self::AccessibilityTurnedOff,
        Self::AccessibilityUnbound,
        Self::AccessibilityDestroyed,
        Self::AccessibilityNotConnectedYet,
        Self::NotificationAccessOff,
        Self::NotificationListenerUnbound,
        Self::Other,
    ];

    pub const fn subcode(self) -> &'static str {
        match self {
            Self::LinkDropped => "link_dropped",
            Self::LinkStalled => "link_stalled",
            Self::HeartbeatLost => "heartbeat_lost",
            Self::ProtocolError => "protocol_error",
            Self::Replaced => "replaced_by_new_connection",
            Self::ClosedByHost => "closed_by_host",
            Self::Unpaired => "unpaired",
            Self::RevokedOnPhone => "revoked_on_phone",
            Self::AccessibilityTurnedOff => "accessibility_turned_off",
            Self::AccessibilityUnbound => "accessibility_service_unbound",
            Self::AccessibilityDestroyed => "accessibility_service_destroyed",
            Self::AccessibilityNotConnectedYet => "accessibility_not_connected_yet",
            Self::NotificationAccessOff => "notification_access_off",
            Self::NotificationListenerUnbound => "notification_listener_unbound",
            Self::Other => "other",
        }
    }

    pub fn from_subcode(subcode: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.subcode() == subcode)
    }

    /// The cause a phone gives for a missing service, in the words of its health answer.
    pub fn from_phone(reason: &str) -> Self {
        match reason {
            "turned_off" => Self::AccessibilityTurnedOff,
            "service_unbound" => Self::AccessibilityUnbound,
            "service_destroyed" => Self::AccessibilityDestroyed,
            "not_connected_yet" => Self::AccessibilityNotConnectedYet,
            "notification_access_off" => Self::NotificationAccessOff,
            "notification_listener_unbound" => Self::NotificationListenerUnbound,
            _ => Self::Other,
        }
    }

    /// The receipt code this cause explains.
    pub const fn error_code(self) -> &'static str {
        match self {
            Self::AccessibilityTurnedOff
            | Self::AccessibilityUnbound
            | Self::AccessibilityDestroyed
            | Self::AccessibilityNotConnectedYet
            | Self::Other => "accessibility_unavailable",
            Self::NotificationAccessOff => "notification_access_unavailable",
            Self::NotificationListenerUnbound => "notification_listener_unbound",
            _ => "device_not_found",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::LinkDropped => "The phone's connection to this computer ended.",
            Self::LinkStalled => {
                "The phone took no data for too long, so the connection was ended."
            }
            Self::HeartbeatLost => "The phone stopped answering, so the connection was ended.",
            Self::ProtocolError => {
                "The phone sent data this computer cannot read, so the connection was ended."
            }
            Self::Replaced => {
                "The phone connected again, and the new connection replaced this one."
            }
            Self::ClosedByHost => "This computer ended the phone's connection.",
            Self::Unpaired => "The phone is no longer paired with this computer.",
            Self::RevokedOnPhone => "The person took this computer's access back on the phone.",
            Self::AccessibilityTurnedOff => "Screen control is switched off on the phone.",
            Self::AccessibilityUnbound => {
                "Android disconnected GOAT Bridge's accessibility service."
            }
            Self::AccessibilityDestroyed => "Android stopped GOAT Bridge's accessibility service.",
            Self::AccessibilityNotConnectedYet => {
                "Android has not started GOAT Bridge's accessibility service yet."
            }
            Self::NotificationAccessOff => "Notification access is switched off on the phone.",
            Self::NotificationListenerUnbound => {
                "Android has not connected GOAT Bridge's notification listener."
            }
            Self::Other => "The phone cannot show its screen right now.",
        }
    }

    pub const fn next_step(self) -> &'static str {
        match self {
            Self::LinkDropped | Self::LinkStalled | Self::HeartbeatLost => {
                "GOAT Bridge dials again by itself. Wait briefly and check device.list. If the phone does not come back, ask the person to open GOAT Bridge, check the phone's network and allow the app to run in the background."
            }
            Self::ProtocolError => {
                "Ask the person to update GOAT Bridge on the phone and GOAT on this computer."
            }
            Self::Replaced => "Call phone.observe() and phone.claimControl() again.",
            Self::ClosedByHost => {
                "Ask the person whether device support is on in this computer's settings."
            }
            Self::Unpaired | Self::RevokedOnPhone => {
                "Ask the person to pair the phone again if they still want it to be used."
            }
            Self::AccessibilityTurnedOff => {
                "Ask the person to turn on GOAT Bridge under Settings > Accessibility on the phone, then call phone.observe()."
            }
            Self::AccessibilityUnbound | Self::AccessibilityDestroyed => {
                "Wait briefly and call phone.observe(). If it stays away, ask the person to turn GOAT Bridge off and on again under Settings > Accessibility on the phone."
            }
            Self::AccessibilityNotConnectedYet => {
                "Wait a few seconds and call phone.observe(). If it stays away, ask the person to open GOAT Bridge on the phone."
            }
            Self::NotificationAccessOff => {
                "Ask the person to allow notification access for GOAT Bridge in the phone's settings."
            }
            Self::NotificationListenerUnbound => {
                "Wait briefly and try again. If it stays away, ask the person to turn notification access for GOAT Bridge off and on again."
            }
            Self::Other => {
                "Ask the person to open GOAT Bridge on the phone and follow what it says."
            }
        }
    }

    /// The value of [DISCONNECT_DIAGNOSTICS_FIELD].
    pub fn diagnostics(self) -> Value {
        json!({ "subcode": self.subcode(), "message": self.message(), "nextStep": self.next_step() })
    }

    /// The cause named in the detail of a receipt. Anything but a known subcode is ignored.
    pub fn of_detail(detail: &Value) -> Option<Self> {
        let subcode = detail.get(DISCONNECT_DIAGNOSTICS_FIELD)?.get("subcode")?;
        Self::from_subcode(subcode.as_str()?)
    }
}

impl std::fmt::Display for DisconnectCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cause_has_its_own_code_and_says_what_to_do() {
        let codes: std::collections::BTreeSet<_> =
            DisconnectCause::ALL.iter().map(|c| c.subcode()).collect();
        assert_eq!(codes.len(), DisconnectCause::ALL.len());
        for cause in DisconnectCause::ALL {
            assert_eq!(DisconnectCause::from_subcode(cause.subcode()), Some(cause));
            assert!(!cause.message().is_empty() && !cause.next_step().is_empty());
            let detail = json!({ DISCONNECT_DIAGNOSTICS_FIELD: cause.diagnostics() });
            assert_eq!(DisconnectCause::of_detail(&detail), Some(cause));
        }
    }

    #[test]
    fn a_reason_or_code_from_outside_is_never_passed_on() {
        let made_up = DisconnectCause::from_phone("hunter2 was typed");
        assert_eq!(made_up, DisconnectCause::Other);
        assert!(!made_up.diagnostics().to_string().contains("hunter2"));
        let detail = json!({ DISCONNECT_DIAGNOSTICS_FIELD: { "subcode": "hunter2" } });
        assert_eq!(DisconnectCause::of_detail(&detail), None);
    }
}
