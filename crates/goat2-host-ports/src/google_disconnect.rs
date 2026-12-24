//! A confirmed disconnect of a Google Workspace connector: find what its data reached, stop those
//! threads, and remove it (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).
//!
//! 1. `Confirmed` is written before anything stops. From then on the connector cannot be signed in.
//! 2. The connector is signed out and the threads stop. This repeats until no thread is added.
//! 3. `Fenced` fixes the threads, their last lines, their new epochs and the files to delete.
//! 4. Logs, search rows, memory, recovery copies and engine sessions go. Every step can run again.
//! 5. The connector is uninstalled, the journal goes, and the threads take work again.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{
    Actor, CreationSource, EngineDriver, Epoch, GoogleDisconnectPreview, GoogleDisconnectResult,
    InputSource, McpOAuthErrorCode, RunId, ThreadId, TurnItem,
};
use goat2_host_memory::MemoryService;

use crate::api::{Reason, Refusal};
use crate::connectors::ConnectorService;
use crate::connectors::google_purge::{EngineSession, PurgeJournals};
use crate::store::ThreadStore;
use goat2_engine_api::SessionRemoved;

mod notices;
mod plan;
mod run;

pub use run::GoogleDisconnect;

/// Whether an unfinished disconnect holds `id`, or the thread it is a side chat of.
/// When the connector service did not open, its journals cannot be asked, so every thread is held
/// while one is on disk.
pub fn purge_fences(
    connectors: Option<&ConnectorService>,
    store: &dyn ThreadStore,
    data_dir: &Path,
    id: &ThreadId,
) -> bool {
    match connectors {
        Some(svc) if svc.google_purges.all().is_empty() => false,
        Some(svc) => {
            let main = store.card(id).and_then(|card| card.side_chat_of);
            svc.google_purges.fences(id) || main.is_some_and(|main| svc.google_purges.fences(&main))
        }
        None => PurgeJournals::left_in(data_dir),
    }
}

/// Whether any disconnect is unfinished: a restored thread could bring its data back.
pub fn purge_unfinished(connectors: Option<&ConnectorService>, data_dir: &Path) -> bool {
    match connectors {
        Some(svc) => !svc.google_purges.all().is_empty(),
        None => PurgeJournals::left_in(data_dir),
    }
}

/// Take what a Google Workspace connector returned out of a row before it is stored or sent to a
/// client. In a run that called one, that includes rows whose server the engine did not name.
pub fn strip_google_tool_item(
    item: &mut TurnItem,
    connectors: Option<&ConnectorService>,
    thread_id: &ThreadId,
    run_id: &RunId,
    driver: Option<&EngineDriver>,
    pgen: Option<u64>,
) {
    if goat2_contracts::strip_google_tool_data(item) {
        return;
    }
    let Some(connectors) = connectors else {
        return;
    };
    // Claude reads a long result back from the file it saved it in, also in a later run.
    if goat2_contracts::strip_saved_result_data(
        item,
        &connectors.google_access.called_by(thread_id),
    ) {
        return;
    }
    // These engines always name the server of an MCP call.
    if matches!(
        driver,
        Some(EngineDriver::Codex | EngineDriver::ClaudeAgent)
    ) {
        return;
    }
    let called = connectors.google_access.called_in(thread_id, run_id, pgen);
    goat2_contracts::strip_unnamed_tool_data(item, &called);
}

/// Whether an input was typed by a person rather than sent by an agent, system, or MCP call.
pub fn is_typed_by_person(
    from: &InputSource,
    sender_thread_id: Option<&ThreadId>,
    created_by: Option<&Actor>,
    creation_source: Option<&CreationSource>,
) -> bool {
    from.is_human()
        && sender_thread_id.is_none()
        && !matches!(created_by, Some(Actor::Agent | Actor::System))
        && !matches!(creation_source, Some(CreationSource::Mcp))
}

/// Passing refusal returned while a confirmed disconnect clears a thread.
pub fn purge_fence_refusal() -> Refusal {
    Refusal::passing(
        Reason::NotAllowed,
        "This conversation is being cleared after a disconnect. Try again in a moment.",
    )
}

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
