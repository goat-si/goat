//! One state rule for every app.

use super::query::ConnectAppLocalState;
use super::types::{ConnectAppState as State, ConnectAppStateReason as Reason};
use super::wire::Connector;

/// What the host's record says, before the app's own sign-in state is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HostState {
    pub state: State,
    pub reason: Option<Reason>,
    /// A person has to sign in or consent again.
    pub needs_reauth: bool,
}

impl HostState {
    pub const fn new(state: State, reason: Option<Reason>) -> Self {
        Self {
            state,
            reason,
            needs_reauth: false,
        }
    }

    const fn needing_reauth(state: State, reason: Option<Reason>) -> Self {
        Self {
            state,
            reason,
            needs_reauth: true,
        }
    }
}

/// Whether this app has worked with a sign-in before.
pub(super) fn was_signed_in(connector: &Connector) -> bool {
    connector.consented || connector.accounts.iter().any(|a| !a.needs_sign_in)
}

/// State of an installed connector. The first rule that matches decides.
pub(super) fn connector_state(connector: &Connector, oauth: bool) -> HostState {
    let onboarding = connector.onboarding.as_str();
    let health = connector.health.as_str();
    let any_signed_in = connector.accounts.iter().any(|a| !a.needs_sign_in);
    // An app that lists no account can still work: some servers need no sign-in.
    let all_signed_out = oauth && !connector.accounts.is_empty() && !any_signed_in;
    let signed_out = if was_signed_in(connector) {
        HostState::needing_reauth(State::NeedsReauth, Some(Reason::SignedOut))
    } else {
        HostState::needing_reauth(State::NotConnected, Some(Reason::SignInRequired))
    };

    match onboarding {
        "pending_approval" => return HostState::new(State::PendingApproval, None),
        "failed" => return HostState::new(State::Failed, Some(Reason::InstallFailed)),
        // The host writes this when a person declines an install. Switching an app off only clears `enabled`.
        "disabled" => return HostState::new(State::NotConnected, Some(Reason::InstallDeclined)),
        "expired" => {
            return HostState::needing_reauth(State::NeedsReauth, Some(Reason::SessionExpired));
        }
        _ => {}
    }
    if onboarding == "needs_reconsent" || health == "needs_reconsent" {
        // Consent cannot help while nobody is signed in.
        return if all_signed_out {
            signed_out
        } else {
            HostState::needing_reauth(State::NeedsReconsent, None)
        };
    }
    let failed_check = match health {
        "degraded" => Some(Reason::CheckFailed),
        "refused" => Some(Reason::Refused),
        "unreachable" => Some(Reason::Unreachable),
        _ => None,
    };
    let in_progress = match onboarding {
        "auth_in_progress" => Some(Reason::SigningIn),
        "verifying" => Some(Reason::Verifying),
        "draft" | "installing" if oauth => Some(Reason::Installing),
        _ => None,
    };
    if let Some(reason) = in_progress.filter(|_| connector.enabled) {
        return HostState::new(State::Connecting, Some(reason));
    }
    // A failed check after the first sign-in leaves the setup state at `needs_auth`, although the account is signed in.
    let checked_after_sign_in = any_signed_in && failed_check.is_some();
    let asks_for_auth =
        health == "needs_auth" || (onboarding == "needs_auth" && !checked_after_sign_in);
    if oauth && (asks_for_auth || all_signed_out) {
        return signed_out;
    }

    let mut result = if !connector.enabled {
        HostState::new(State::NotConnected, Some(Reason::TurnedOff))
    } else if failed_check.is_some() {
        HostState::new(State::Failed, failed_check)
    } else if asks_for_auth || matches!(onboarding, "draft" | "installing") {
        // Without OAuth there is nothing to sign in to. The host has not verified the app yet.
        HostState::new(State::NotConnected, Some(Reason::NotVerified))
    } else {
        match (onboarding, health) {
            ("connected", "healthy") => HostState::new(State::Connected, None),
            (_, "stopped") => HostState::new(State::NotConnected, Some(Reason::Stopped)),
            _ => HostState::new(State::NotConnected, Some(Reason::Unknown)),
        }
    };
    result.needs_reauth = oauth && connector.accounts.iter().any(|a| a.needs_sign_in);
    result
}

/// Adds what the app knows. The host's word stands when it says connected, waiting for approval or for consent.
pub(super) fn with_local(
    host: HostState,
    local: Option<ConnectAppLocalState>,
) -> (State, Option<Reason>) {
    let replaceable = !matches!(
        host.state,
        State::Connected | State::PendingApproval | State::NeedsReconsent
    );
    match local.filter(|_| replaceable) {
        Some(ConnectAppLocalState::Connecting) => (State::Connecting, Some(Reason::SigningIn)),
        Some(ConnectAppLocalState::Cancelled) => (State::Cancelled, None),
        Some(ConnectAppLocalState::Failed) => (State::Failed, Some(Reason::SignInFailed)),
        None => (host.state, host.reason),
    }
}
