//! `docs.search` (`goat_docs_search`) and `docs.read` (`goat_docs_read`) MCP handlers.
//!
//! Serves embedded built-in GOAT documentation alongside safe, strictly-bounded reads of
//! Markdown and plain-text documentation files under the caller's `<workspace>/docs/` folder.

use std::path::PathBuf;

use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

// The `docs.search` / `docs.read` arguments, the bundled catalog and the host-free search and read
// logic live in goat2-host-ports.
use goat2_host_ports::mcp::control_extended::invalid_params;
pub use goat2_host_ports::mcp::docs::*;

/// Resolves the caller's workspace root directory from their thread card, if any.
pub(crate) async fn caller_workspace_root(host: &Host, caller: &Caller) -> Option<PathBuf> {
    let card = host.store().card(&caller.thread_id)?;
    let raw = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    let probe = path.clone();
    goat2_host_worktree::fs_gate::probe(path.clone(), move || probe.is_dir())
        .await
        .ok()?
        .then_some(path)
}

/// Host entrypoint for `docs.search`.
pub(crate) async fn handle_search(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsSearchArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let fenced = super::fenced_paths::fenced(caller);
    let workspace_root = caller_workspace_root(host, caller).await;
    let data_dir = host.options().data_dir.clone();
    tokio::task::spawn_blocking(move || {
        search_docs_for(
            args,
            workspace_root.as_deref(),
            Some(&data_dir),
            fenced.as_ref(),
        )
    })
    .await
    .unwrap_or_else(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "docs_search_failed",
            "Documentation search failed unexpectedly.",
            true,
        )
    })
}

/// Host entrypoint for `docs.read`.
pub(crate) async fn handle_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let args: DocsReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let fenced = super::fenced_paths::fenced(caller);
    let workspace_root = caller_workspace_root(host, caller).await;
    let data_dir = host.options().data_dir.clone();
    let reading = tokio::task::spawn_blocking(move || {
        read_doc_for(
            args,
            workspace_root.as_deref(),
            Some(&data_dir),
            fenced.as_ref(),
        )
    });
    reading.await.unwrap_or_else(|_| {
        SurfaceResult::err(
            ErrorCode::Internal,
            "docs_read_failed",
            "Documentation read failed unexpectedly.",
            true,
        )
    })
}
