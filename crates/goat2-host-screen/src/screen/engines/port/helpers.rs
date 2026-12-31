use super::super::chrome::family::{format_profile_labels, is_aside};
use super::super::routing;
use crate::chrome_bridge::broker::ConnectedProfileInfo;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::{
    ScreenTabOutcome, ScreenTabReceiptKind, ScreenTabRefusalReason,
};
use goat2_contracts::{BrowserEngine, EngineAttempt, EngineDiagnosisState};

pub(super) fn requested_plan(engine: &BrowserEngine, local_dev_page: bool) -> routing::EnginePlan {
    routing::EnginePlan {
        order: vec![engine.clone()],
        why: routing::PlanWhy::Named { local_dev_page },
    }
}

/// True when a send provably changed nothing, so trying the next engine opens no second tab.
///
/// Only an engine that could not serve at all (unavailable, not connected, out of tabs) falls
/// through. Any other refusal (a blocked page, a permission) is the answer for this open, and a
/// refusal whose receipt says the request was dispatched (or is unknown) may have landed.
pub(super) fn nothing_reached_a_page(sent: &TabSend) -> bool {
    match sent {
        TabSend::Unavailable | TabSend::NotSent => true,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason, receipt, ..
        }) => {
            matches!(
                reason,
                ScreenTabRefusalReason::Unavailable
                    | ScreenTabRefusalReason::Disconnected
                    | ScreenTabRefusalReason::ExtensionNotConnected
                    | ScreenTabRefusalReason::ProfileSelectionRequired
                    | ScreenTabRefusalReason::TabLimit
            ) && receipt
                .as_ref()
                .is_none_or(|r| r.kind == ScreenTabReceiptKind::Refused)
        }
        _ => false,
    }
}

pub(super) fn attempt(engine: &BrowserEngine, sent: &TabSend) -> EngineAttempt {
    let reason = match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { .. }) => None,
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
            Some(format!("refused the tab ({})", reason.as_str()))
        }
        TabSend::Unavailable => Some("no browser was available".to_owned()),
        TabSend::NotSent => Some("the request was not sent in time".to_owned()),
        TabSend::Answered(ScreenTabOutcome::Unknown { reason })
            if matches!(reason.as_str(), "navigation_failed" | "navigation_blocked") =>
        {
            Some("the page did not load".to_owned())
        }
        TabSend::NoAnswer
        | TabSend::Answered(ScreenTabOutcome::Unknown { .. } | ScreenTabOutcome::Other(_)) => {
            Some("no answer; the tab may have opened".to_owned())
        }
    };
    EngineAttempt {
        engine: engine.clone(),
        ok: reason.is_none(),
        reason,
    }
}

pub(super) fn refused(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

/// Chrome and Aside can be connected through the extension; another engine this host does not run is unavailable.
pub(super) fn missing_engine(engine: &BrowserEngine) -> ScreenTabRefusalReason {
    if matches!(engine, BrowserEngine::Chrome | BrowserEngine::Aside) {
        ScreenTabRefusalReason::ExtensionNotConnected
    } else {
        ScreenTabRefusalReason::Unavailable
    }
}

/// Why no single connected profile fits, with the ones to choose from.
pub(super) fn unpinned_reason(
    reason: &ScreenTabRefusalReason,
    aside: bool,
    connected: &[ConnectedProfileInfo],
) -> String {
    if *reason != ScreenTabRefusalReason::ProfileSelectionRequired {
        return "extension not connected".to_owned();
    }
    let labels = format_profile_labels(connected.iter().filter(|p| !aside || is_aside(p)));
    let reason = format!("profile selection required: connected profiles are {labels}");
    reason
        .chars()
        .take(goat2_contracts::SCREEN_ENGINE_MAX_REASON_CHARS)
        .collect()
}

pub(super) fn consent_refusal() -> ScreenTabRefusalReason {
    ScreenTabRefusalReason::Unknown("chrome_access_refused".into())
}

pub(super) fn chrome_refused() -> TabSend {
    refused(consent_refusal())
}

pub(super) fn diagnosis_to_refusal(state: &EngineDiagnosisState) -> ScreenTabRefusalReason {
    match state {
        EngineDiagnosisState::ExtensionNotConnected => {
            ScreenTabRefusalReason::ExtensionNotConnected
        }
        EngineDiagnosisState::ProfileSelectionRequired => {
            ScreenTabRefusalReason::ProfileSelectionRequired
        }
        EngineDiagnosisState::VersionMismatch => ScreenTabRefusalReason::VersionMismatch,
        EngineDiagnosisState::NotRunning | EngineDiagnosisState::NotInstalled => {
            ScreenTabRefusalReason::Unavailable
        }
        EngineDiagnosisState::NotSignedIn => ScreenTabRefusalReason::NotAuthorized,
        EngineDiagnosisState::Busy => ScreenTabRefusalReason::Unavailable,
        EngineDiagnosisState::Ready | EngineDiagnosisState::Unknown(_) => {
            ScreenTabRefusalReason::Unavailable
        }
    }
}

pub(super) fn is_ok(sent: &TabSend) -> bool {
    matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
}
