//! Remote live access on the socket paths (owner 2026-12-09, opt-out): a person on another machine
//! (`/mesh/panel_stream`) or a paired phone (`/ws`) watches a live surface only while this host's
//! `remoteLiveAccess` allows `view`, and takes over or sends input only while it allows `control`.
//! Takes and inputs carry their [LiveAccessTicket] into the [super::LiveViewControlQueue], whose
//! worker checks it right before acting; a lowering also clears the connection's control tokens
//! synchronously (from inside the settings write), so a lease or input admitted earlier ends at once.

use goat2_contracts::{LiveAccessMode, LiveAccessSurface, PreviewFrameSurface};
use goat2_host_kit::live_access::{LiveAccessDenied, LiveAccessState, LiveAccessTicket};
use tokio::sync::watch;

use crate::api::WsHost;

/// The live access surface of a preview surface.
pub(crate) fn surface_of(surface: PreviewFrameSurface) -> LiveAccessSurface {
    match surface {
        PreviewFrameSurface::Desktop => LiveAccessSurface::Desktop,
        PreviewFrameSurface::Browser => LiveAccessSurface::Browser,
    }
}

/// The preview surface of a live access surface (devices have none on these sockets).
pub(crate) fn preview_surface_of(surface: LiveAccessSurface) -> Option<PreviewFrameSurface> {
    match surface {
        LiveAccessSurface::Desktop => Some(PreviewFrameSurface::Desktop),
        LiveAccessSurface::Browser => Some(PreviewFrameSurface::Browser),
        LiveAccessSurface::Devices => None,
    }
}

/// Admits one remote live request. `Ok(None)`: this host serves no settings, so it enforces none.
pub(crate) fn admit(
    host: &dyn WsHost,
    surface: PreviewFrameSurface,
    need: LiveAccessMode,
) -> Result<Option<LiveAccessTicket>, LiveAccessDenied> {
    match host.live_access() {
        Some(fence) => fence.admit(surface_of(surface), need).map(Some),
        None => Ok(None),
    }
}

/// The command error of a refusal (`live_access_off`, `live_access_view_only`, `live_access_revoked`).
pub(crate) fn denied_error(denied: LiveAccessDenied) -> goat2_contracts::CommandError {
    goat2_contracts::CommandError {
        code: goat2_contracts::AgentSurfaceErrorCode::PermissionDenied,
        reason: denied.reason().to_owned(),
        message: denied.message(),
        retryable: false,
        details: None,
    }
}

/// The ticket's refusal, if it lost its admission.
pub(crate) fn ticket_refusal(ticket: Option<&LiveAccessTicket>) -> Option<LiveAccessDenied> {
    ticket.and_then(|t| t.check().err())
}

/// Waits for the next change of the fence; never resolves when there is no fence. Cancel-safe.
pub(crate) async fn changed(rx: &mut Option<watch::Receiver<LiveAccessState>>) -> LiveAccessState {
    match rx {
        Some(rx) => {
            if rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            *rx.borrow_and_update()
        }
        None => std::future::pending().await,
    }
}

/// The preview surfaces a remote viewer may no longer watch.
pub(crate) fn unwatchable(state: &LiveAccessState) -> Vec<PreviewFrameSurface> {
    [PreviewFrameSurface::Desktop, PreviewFrameSurface::Browser]
        .into_iter()
        .filter(|s| state.mode(surface_of(*s)) < LiveAccessMode::View)
        .collect()
}
