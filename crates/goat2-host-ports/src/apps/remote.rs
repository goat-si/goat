//! The MCP server of an app that runs somewhere else, as the hub sees it. goat2-host-mcp calls it.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretPlaintext;
use goat2_contracts::goat_app::{GoatAppCaller, GoatAppTool};
use goat2_host_secrets::vault::AppUse;
use serde_json::{Value, json};

use super::tools::{app_refusal, not_available};
use super::{AppsHub, refusal, store_refusal};
use crate::api::{ErrorCode, SurfaceError};

/// Most pages of a server's list of tools that are read to find one.
const MAX_PAGES: usize = 8;
/// How long that may take in all.
const LOOKUP_PATIENCE: Duration = Duration::from_secs(60);

/// Where a request goes and what it carries, for this one request.
pub struct RemoteServer {
    pub app_id: String,
    pub url: String,
    /// The owner named a server on this computer. Every other address has to be a public one.
    pub on_this_computer: bool,
    pub bearer: SecretPlaintext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    /// GOAT does not call this address.
    Address(&'static str),
    Unreachable,
    Timeout,
    /// It does not take the secret.
    Unauthorized,
    /// It answers, but not as an MCP server does.
    Protocol(String),
    /// Its own JSON-RPC error.
    Refused(String),
}

#[async_trait]
pub trait RemoteMcp: Send + Sync {
    /// The result of one MCP request. Neither it nor an error holds the bearer.
    async fn request(
        &self,
        server: &RemoteServer,
        method: &'static str,
        params: Value,
    ) -> Result<Value, RemoteError>;
}

fn failed(error: RemoteError) -> Box<SurfaceError> {
    let unavailable =
        |message: &str| refusal(ErrorCode::Unavailable, "app_tool_unavailable", message);
    match error {
        RemoteError::Address(why) => refusal(
            ErrorCode::FailedPrecondition,
            "app_server_not_allowed",
            &format!("GOAT does not call the address of the app's server: {why}."),
        ),
        RemoteError::Unreachable => unavailable("The app's server cannot be reached."),
        RemoteError::Unauthorized => refusal(
            ErrorCode::FailedPrecondition,
            "app_server_refused_secret",
            "The app's server does not accept the secret the owner bound for it.",
        ),
        RemoteError::Protocol(why) => unavailable(&format!(
            "The app's server does not answer as an MCP server: {why}"
        )),
        RemoteError::Timeout => refusal(
            ErrorCode::Timeout,
            "app_tool_timeout",
            "The app's server did not answer in time. It may still finish what you asked for.",
        ),
        RemoteError::Refused(message) => app_refusal("tool_failed", &message),
    }
}

impl AppsHub {
    /// The server of an app as the owner set it, with the secret it is called with.
    async fn server(
        self: &Arc<Self>,
        caller: GoatAppCaller,
        app_id: &str,
    ) -> Result<RemoteServer, Box<SurfaceError>> {
        let lock = self.lock(app_id);
        let _unchanged = lock.read().await;
        let app_id = app_id.to_owned();
        self.blocking(move |hub| {
            let app = hub.store.get(&app_id).map_err(store_refusal)?;
            if !app.permissions.allows(caller) {
                return Err(not_available(caller));
            }
            let Some(server) = app.server() else {
                let message = "The app is not connected to its server. Its owner sets the address with set_bridge, or turns the network on again with set_permissions.";
                return Err(refusal(
                    ErrorCode::FailedPrecondition,
                    "app_not_connected",
                    message,
                ));
            };
            // No server is called without a secret.
            hub.parts.vault.refuse_closed()?;
            let slot = app.manifest.bearer_slot(&server);
            let Some(key) = slot.and_then(|slot| app.vault_key(slot)) else {
                let message = "No secret is bound for the app's server. Its owner binds one with bind_secret.";
                return Err(refusal(
                    ErrorCode::FailedPrecondition,
                    "secret_not_bound",
                    message,
                ));
            };
            let origin = server.origin();
            let usage = AppUse::Bearer(origin.as_deref());
            let bearer = hub.parts.vault.value(key, usage)?.value;
            Ok(RemoteServer {
                app_id,
                on_this_computer: server.is_loopback(),
                url: server.url,
                bearer,
            })
        })
        .await
    }

    pub(super) async fn call_server(
        self: &Arc<Self>,
        caller: GoatAppCaller,
        app_id: &str,
        tool: &str,
        args: Value,
    ) -> Result<Value, Box<SurfaceError>> {
        let server = self.server(caller, app_id).await?;
        let call = json!({ "name": tool, "arguments": args });
        let called = self.parts.servers.request(&server, "tools/call", call);
        called.await.map_err(failed)
    }

    /// What the server of an app says about one of the tools the app declares.
    pub(super) async fn ask_server(
        self: &Arc<Self>,
        caller: GoatAppCaller,
        app_id: &str,
        tool: &str,
    ) -> Result<Option<GoatAppTool>, Box<SurfaceError>> {
        let server = self.server(caller, app_id).await?;
        let found = tokio::time::timeout(LOOKUP_PATIENCE, self.find_tool(&server, tool));
        let found = found.await.unwrap_or(Err(RemoteError::Timeout));
        found.map_err(failed)
    }

    async fn find_tool(
        &self,
        server: &RemoteServer,
        tool: &str,
    ) -> Result<Option<GoatAppTool>, RemoteError> {
        let mut params = json!({});
        for _ in 0..MAX_PAGES {
            let listed = self.parts.servers.request(server, "tools/list", params);
            let mut page = listed.await?;
            let tools = page.get_mut("tools").and_then(Value::as_array_mut);
            let mut tools = tools.into_iter().flatten();
            if let Some(found) = tools.find(|found| found["name"] == tool) {
                return Ok(serde_json::from_value(found.take()).ok());
            }
            let Some(next) = page["nextCursor"].as_str() else {
                break;
            };
            params = json!({ "cursor": next });
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "remote_tests.rs"]
pub(super) mod tests;
