//! GOAT 2 host: the WebSocket API (PART_HOT Wave 2 W2-ws, `docs/lanes/PART_HOT_W2.md` §2): the UI
//! router and its streams, the phone and peer routers, the remote panel and remote thread streams,
//! phone pairing, and the frame glue of files and search, moved out of goat2-host. It reaches the
//! host only through `WsHost` (goat2-host-ports); goat2-host re-exports every item at its old path,
//! and the five panel functions that take a whole `Host` stay in goat2-host's `ws/remote_panel`.
//!
//! Modules keep goat2-host's layout (`ws`, `phone_pairing`, `files::ws`, `search::ws`) so moved
//! files are git renames and their `crate::...` paths and test names stay the same.

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

pub mod account_http;
pub mod agent_approvals_http;
pub mod aside_http;
pub mod bot_api_http;
pub mod bot_api_ws;
pub mod bot_avatar_http;
pub mod browser_state_http;
pub mod channel_oauth_http;
pub mod chrome_bridge_http;
mod chrome_bridge_ws;
pub mod connectors_http;
pub mod fleet_routing_http;
pub mod goat_apps_http;
pub mod google_disconnect_http;
#[cfg(test)]
mod google_disconnect_http_tests;
pub mod help_docs_http;
pub(crate) mod http_common;
pub mod http_wire;
mod machine_check_ws;
pub mod mcp_oauth_http;
pub(crate) mod mcp_oauth_loopback;
pub(crate) mod mcp_oauth_loopback_socket;
pub mod mcp_oauth_relay;
pub mod media_gen_http;
pub(crate) mod peer_http_proxy;
pub mod peer_mcp_proxy;
pub mod phone_pairing;
pub mod problem_report_http;
pub mod provider_oauth_relay;
pub mod remote_mcp_http;
pub mod stage_http;
pub mod support_share_http;
pub mod theme_studio_http;
pub mod ws;
pub mod ws_remote;
pub use ws_remote::WsRemoteDispatch;

/// Combined local-UI HTTP router for `/api/account/*`, `/api/fleet/{runtime-status,routing-settings}`,
/// `/api/fleet/remote-mcp/*` and, when the host has the broker, `/api/mcp/oauth/*` (W4-5).
pub fn auth_routing_router(
    host: (
        std::sync::Arc<dyn api::WsHost>,
        std::sync::Arc<goat2_host_kit::settings::SettingsStore>,
    ),
    auth: (std::path::PathBuf, String, http_guard::HttpGuard),
) -> axum::Router {
    let mcp_oauth = match host.0.mcp_oauth_api() {
        Some(api) => mcp_oauth_http::router(
            api,
            auth.1.clone(),
            auth.2.clone(),
            Some(std::sync::Arc::new(mcp_oauth_relay::PenRelay(
                host.0.clone(),
            ))),
        ),
        None => axum::Router::new(),
    };
    account_http::router_with_host(
        auth.0.clone(),
        Some(host.0.clone()),
        auth.1.clone(),
        auth.2.clone(),
    )
    .merge(mcp_oauth)
    .merge(channel_oauth_http::router_for_ws_host(host.0.clone()))
    .merge(fleet_routing_http::router(
        host.0.clone(),
        host.1,
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(media_gen_http::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(bot_avatar_http::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(ws::control_media::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(ws::control_proofs::router(
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(chrome_bridge_http::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(browser_state_http::router(
        host.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(aside_http::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(chrome_bridge_ws::router(
        host.0.clone(),
        auth.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(google_disconnect_http::router(
        host.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(connectors_http::router(
        host.0.clone(),
        auth.0,
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(problem_report_http::router(
        host.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(help_docs_http::router(auth.1.clone(), auth.2.clone()))
    .merge(theme_studio_http::router(
        host.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(support_share_http::router(
        host.0.clone(),
        auth.1.clone(),
        auth.2.clone(),
    ))
    .merge(remote_mcp_http::router(host.0, auth.1, auth.2))
}

/// The workspace frames' glue (`files/ws.rs`), beside the files service it serves.
pub(crate) mod files {
    pub(crate) use goat2_host_assets::files::*;

    pub mod ws;
}

/// The `search_threads` frame glue (`search/ws.rs`), beside the search index it serves, with the
/// search tests that need it.
pub mod search {
    pub(crate) use goat2_host_search::*;

    /// Federated thread search: the crate's fan-out and wire types plus the Pen-backed client from
    /// goat2-host-mesh (as goat2-host's `search::federated`).
    pub(crate) mod federated {
        #[cfg(test)]
        pub(crate) use goat2_host_mesh::search::PenPeerSearchClient;
        pub(crate) use goat2_host_search::federated::*;
    }
    pub mod ws;

    #[cfg(test)]
    mod federated_host_tests;
    #[cfg(test)]
    mod host_tests;
}

// Path aliases for the moved bodies: `crate::api::WsHost`, `crate::phones::...`, `crate::screen::...`
// and the rest name what goat2-host re-exports at those paths.
pub(crate) use goat2_host_assets::assets;
#[cfg(test)]
pub(crate) use goat2_host_core::stall;
pub(crate) use goat2_host_core::{control, secrets};
pub(crate) use goat2_host_cua as cua;
pub(crate) use goat2_host_diagnostics as diagnostics;
#[cfg(test)]
pub(crate) use goat2_host_engines::engine;
pub(crate) use goat2_host_engines::providers;
pub(crate) use goat2_host_kit::{auth, http_guard, keep_awake, util};
pub(crate) use goat2_host_memory as memory;
#[cfg(test)]
pub(crate) use goat2_host_mesh::pen_links;
pub(crate) use goat2_host_mesh::{phones, remote_links, send_trace};
#[cfg(test)]
pub(crate) use goat2_host_ports::bot;
pub(crate) use goat2_host_ports::{api, checkpoint, core, forge, mcp, terminal, vcs_refs};
pub(crate) use goat2_host_projects as projects;
#[cfg(test)]
pub(crate) use goat2_host_screen::cursor;
pub(crate) use goat2_host_screen::screen;
pub(crate) use goat2_host_speech as speech;
pub(crate) use goat2_host_store as store;

pub(crate) mod worktree {
    #[cfg(all(test, unix))]
    pub(crate) use goat2_host_worktree::*;

    pub(crate) mod wiring {
        pub(crate) use goat2_host_worktree::thread_cwd::resolve_existing_thread_cwd;
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) mod server {
    pub(crate) use goat2_host_kit::net::bind_exclusive;
}
