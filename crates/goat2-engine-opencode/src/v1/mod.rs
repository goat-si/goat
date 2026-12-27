//! OpenCode 1.x: ported from `apps/engine-helper/src/engines/opencode/`.
//!
//! [start] opens the server ([server]) and runs one [session::Session] on it; [probe] and
//! [generate_text] are the inventory and one-shot text paths.

mod attachments;
mod catalog;
mod config;
mod fork;
mod goat_mcp;
mod models_cache;
mod permissions;
mod probe;
mod project;
mod redact;
pub(crate) mod server;
mod session;
mod text_generation;
mod turn_usage;
mod usage_limits;

pub(crate) use fork::fork;
pub(crate) use probe::{variant_capabilities, version_failure};
pub(crate) use usage_limits::read as read_go_usage;

use std::sync::Arc;

use goat2_engine_api::{EngineError, agent_memory_limit::MemoryLimit};

use crate::seam::{Backend, ProbeParams, ProbeReport, Sink, StartParams, TextParams};

/// Port of `apps/engine-helper/src/engines/opencode/index.ts:152-156` (`opencode1Engine.start`):
/// open the owned or external server (the host's skill folders go into its config, the agent
/// gets its own memory scope), then create or resume the session on it.
pub(crate) async fn start(
    params: StartParams,
    sink: Arc<dyn Sink>,
) -> Result<Box<dyn Backend>, EngineError> {
    let skill_dirs: Vec<String> = params
        .skills
        .skill_dirs
        .iter()
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect();
    let opened = server::open(
        params.cwd.clone(),
        params.launch.clone(),
        params.external.clone(),
        &skill_dirs,
        MemoryLimit::Own,
    )
    .await?;
    let session = session::Session::create(opened.server, opened.http, params, sink).await?;
    Ok(Box::new(session))
}

pub(crate) async fn probe(params: ProbeParams) -> Result<ProbeReport, EngineError> {
    probe::probe(params).await
}

pub(crate) async fn generate_text(params: TextParams) -> Result<serde_json::Value, EngineError> {
    text_generation::generate(params).await
}
