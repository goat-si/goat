//! The loopback listener for agents. It serves the MCP endpoint, the gateway of external MCP servers and the upload
//! addresses that agents ask for, and nothing else. So the Vault fence can refuse the host's main port, which also
//! serves the window, the settings and the commands of a person.

use std::net::SocketAddr;

use axum::Router;

use super::{PortGuard, bind_exclusive, with_tcp_nodelay};
use crate::http_guard::{HttpGuard, middleware};

pub(super) struct AgentListener {
    /// The MCP endpoint of agent sessions.
    pub(super) mcp_url: String,
    server: tokio::task::JoinHandle<()>,
    port_guard: PortGuard,
}

impl AgentListener {
    /// Serves `routes` on a free port.
    pub(super) fn start(routes: Router) -> Result<Self, String> {
        let (listener, port_guard) = bind_exclusive(0)?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let app = routes.layer(axum::middleware::from_fn_with_state(
            HttpGuard::for_server(port),
            middleware,
        ));
        let server = tokio::spawn(async move {
            let app = app.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(err) = axum::serve(with_tcp_nodelay(listener), app).await {
                tracing::error!(%err, "agent listener stopped");
            }
        });
        Ok(Self {
            mcp_url: format!("http://127.0.0.1:{port}/mcp"),
            server,
            port_guard,
        })
    }

    /// The port is free again when this returns.
    pub(super) async fn stop(self) {
        self.server.abort();
        let _ = self.server.await;
        drop(self.port_guard);
    }
}
