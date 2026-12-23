//! A confirmed disconnect of a Google Workspace connector: find what its data reached, stop those
//! threads, and remove it (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).
//!
//! 1. `Confirmed` is written before anything stops. From then on the connector cannot be signed in.
//! 2. The connector is signed out and the threads stop. This repeats until no thread is added.
//! 3. `Fenced` fixes the threads, their last lines, their new epochs and the files to delete.
//! 4. Logs, search rows, memory, recovery copies and engine sessions go. Every step can run again.
//! 5. The connector is uninstalled, the journal goes, and the threads take work again.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    Epoch, GoogleDisconnectPreview, GoogleDisconnectResult, McpOAuthErrorCode, ThreadId,
};
use goat2_host_memory::MemoryService;

use crate::api::Refusal;
use crate::connectors::ConnectorService;
use crate::connectors::google_purge::EngineSession;
use crate::store::ThreadStore;
use goat2_engine_api::SessionRemoved;

mod notices;
mod plan;
mod run;

pub use run::GoogleDisconnect;

/// What a disconnect needs of the host that owns threads, memory and engine sessions.
#[async_trait]
pub trait PurgeHost: Send + Sync + 'static {
    fn store(&self) -> Arc<dyn ThreadStore>;
    fn connectors(&self) -> Option<Arc<ConnectorService>>;
    fn data_dir(&self) -> PathBuf;
    fn memory(&self) -> Arc<MemoryService>;
    /// Remove every credential of the MCP server `server`.
    async fn sign_out(&self, server: &str) -> Result<(), McpOAuthErrorCode>;
    /// Remove the MCP server from the settings, with its secrets. One that is not there is done. Blocks.
    fn remove_server(&self, name: &str) -> Result<(), String>;
    /// End the thread's run and engine session. With `clear` it no longer names that session.
    async fn stop(&self, id: &ThreadId, clear: bool) -> Result<(), Refusal>;
    /// Drop what this process and its clients still hold of the thread's old text.
    fn forget_text(&self, id: &ThreadId, epoch: &Epoch);
    /// The thread is free again: start what waited.
    fn wake(&self, id: &ThreadId);
    async fn remove_session(&self, session: &EngineSession) -> Result<SessionRemoved, String>;
}

#[async_trait]
pub trait GoogleDisconnectApi: Send + Sync + 'static {
    /// What a confirmed disconnect of `connector_id` would remove now. Changes nothing.
    async fn preview(&self, connector_id: &str) -> Result<GoogleDisconnectPreview, Refusal>;
    /// Sign the connector out and remove its data. The caller has the person's confirmation. The
    /// work goes on when the caller goes away, and an unfinished one goes on after a restart.
    async fn purge(&self, connector_id: &str) -> Result<GoogleDisconnectResult, Refusal>;
}
