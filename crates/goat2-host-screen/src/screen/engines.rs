//! Browser engines for agent tabs (PRD part3/engines.md section 2): which engine serves a
//! `screen.openTab()` (Aside, Ego or GOAT browser), why, and what was tried first.
//!
//! - [routing] is pure: the order for a URL and [EngineSelection], the local development rule and
//!   the reason text.
//! - [port::RoutingTabPort] is the [crate::screen::relay::TabPort] screen cells use. It checks an
//!   external engine's readiness only when a tab needs it, keeps every tab on the engine that
//!   opened it and records the [goat2_contracts::EngineChoice] each cell reports.
//! - [aside::AsideEngine] drives Aside through one long-lived `aside mcp` server.
//! - [cli_adapter::WrappedCliBrowserEngine] drives a wrapped browser command line (Ego) with one
//!   bounded, validated process per call.
//!
//! [EngineSelection::Default] keeps every tab in GOAT browser; `GOAT2_BROWSER_ENGINE=auto` turns
//! the automatic order on. It stays opt-in until Aside serves observe, click and type.

pub mod app_pages;
pub mod aside;
pub mod chrome;
pub mod chrome_authorizer;
pub mod cli_adapter;
mod mcp_stdio;
pub mod port;
pub mod routing;

pub use aside::{AsideCli, AsideEngine};
pub use chrome::ChromeExtensionEngine;
pub use cli_adapter::WrappedCliBrowserEngine;
pub use port::{ExternalTabEngine, RoutingTabPort};
pub use routing::{ENGINE_ENV, EngineSelection};

use std::path::PathBuf;
use std::sync::Arc;

use crate::chrome_bridge::broker::ChromeBridgeBrokerHandle;

/// The routing port a host serves screen cells with: `builtin` for GOAT browser, Aside and Ego
/// through their CLIs when the selection can use them, and the selection read from [ENGINE_ENV].
pub fn host_routing_port(
    builtin: Arc<dyn crate::screen::relay::TabPort>,
    device: impl Into<String>,
) -> RoutingTabPort {
    host_routing_port_with_chrome(builtin, device, None, None)
}

/// Like [host_routing_port], also registering [ChromeExtensionEngine] backed by the running
/// [ChromeBridgeBrokerHandle] so `screen.openTab({ engine: "chrome" })`,
/// `screen.listTabs({ engine: "chrome" })`, `screen.claimTab({ engine: "chrome", ... })`, and
/// `GOAT2_BROWSER_ENGINE=chrome|auto` can drive connected Chrome profiles.
pub fn host_routing_port_with_chrome(
    builtin: Arc<dyn crate::screen::relay::TabPort>,
    device: impl Into<String>,
    chrome_bridge: Option<ChromeBridgeBrokerHandle>,
    data_dir: Option<PathBuf>,
) -> RoutingTabPort {
    host_routing_port_with_chrome_and_live(builtin, device, chrome_bridge, data_dir).0
}

/// Like [host_routing_port_with_chrome], also handing out the Chrome engine for the live view of its tabs.
pub fn host_routing_port_with_chrome_and_live(
    builtin: Arc<dyn crate::screen::relay::TabPort>,
    device: impl Into<String>,
    chrome_bridge: Option<ChromeBridgeBrokerHandle>,
    data_dir: Option<PathBuf>,
) -> (RoutingTabPort, Option<Arc<ChromeExtensionEngine>>) {
    let selection = EngineSelection::from_env();
    let device = device.into();
    let mut externals: Vec<Arc<dyn ExternalTabEngine>> = Vec::new();
    if selection.uses_external_engines() {
        externals.push(Arc::new(AsideEngine::new(
            device.clone(),
            Arc::new(AsideCli),
        )));
    }
    // Ego only where the plan can reach it; when its CLI is missing its readiness says not
    // installed, so the automatic order skips it without starting anything.
    if matches!(
        selection,
        EngineSelection::Auto | EngineSelection::Explicit(goat2_contracts::BrowserEngine::Ego)
    ) {
        externals.push(Arc::new(WrappedCliBrowserEngine::ego(device.clone())));
    }
    let uses_chrome = chrome_bridge.is_some()
        || matches!(
            selection,
            EngineSelection::Auto
                | EngineSelection::Explicit(goat2_contracts::BrowserEngine::Chrome)
        );
    let chrome = uses_chrome.then(|| {
        Arc::new(ChromeExtensionEngine::new(
            device.clone(),
            chrome_bridge,
            data_dir,
        ))
    });
    if let Some(chrome) = &chrome {
        externals.push(chrome.clone());
    }
    let router = RoutingTabPort::new(builtin, externals, selection, device);
    (router, chrome)
}
