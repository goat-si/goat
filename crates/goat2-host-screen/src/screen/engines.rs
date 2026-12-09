//! Browser engines for agent tabs (PRD part3/engines.md section 2): which engine serves a
//! `screen.openTab()` (Aside, Ego or GOAT browser), why, and what was tried first.
//!
//! - [routing] is pure: the order for a URL and [EngineSelection], the local development rule and
//!   the reason text.
//! - [port::RoutingTabPort] is the [crate::screen::relay::TabPort] screen cells use. It checks an
//!   external engine's readiness only when a tab needs it, keeps every tab on the engine that
//!   opened it and records the [goat2_contracts::EngineChoice] each cell reports.
//! - [aside::AsideEngine] drives Aside through one long-lived `aside mcp` server.
//!
//! [EngineSelection::Default] keeps every tab in GOAT browser; `GOAT2_BROWSER_ENGINE=auto` turns
//! the automatic order on. It stays opt-in until Aside serves observe, click and type.

pub mod aside;
mod mcp_stdio;
pub mod port;
pub mod routing;

pub use aside::{AsideCli, AsideEngine};
pub use port::{ExternalTabEngine, RoutingTabPort};
pub use routing::{ENGINE_ENV, EngineSelection};

use std::sync::Arc;

/// The routing port a host serves screen cells with: `builtin` for GOAT browser, Aside through
/// its CLI when the selection can use it, and the selection read from [ENGINE_ENV].
pub fn host_routing_port(
    builtin: Arc<dyn crate::screen::relay::TabPort>,
    device: impl Into<String>,
) -> RoutingTabPort {
    let selection = EngineSelection::from_env();
    let device = device.into();
    let externals: Vec<Arc<dyn ExternalTabEngine>> = if selection.uses_external_engines() {
        vec![Arc::new(AsideEngine::new(
            device.clone(),
            Arc::new(AsideCli),
        ))]
    } else {
        Vec::new()
    };
    RoutingTabPort::new(builtin, externals, selection, device)
}
