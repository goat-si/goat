//! OpenCode OpenCode 1.x: ported from `apps/engine-helper/src/engines/opencode/`.
//!
//! SCAFFOLD: the three entry points below are the seam the core calls ([crate::seam]); the
//! backend port replaces their bodies. They refuse until then, so nothing half-built runs.

mod catalog;
mod config;
mod probe;
pub(crate) mod server;
mod text_generation;
mod turn_usage;
mod usage_limits;

pub(crate) use probe::variant_capabilities;
pub(crate) use usage_limits::read as read_go_usage;

use std::sync::Arc;

use goat2_engine_api::EngineError;

use crate::seam::{Backend, ProbeParams, ProbeReport, Sink, StartParams, TextParams};

pub(crate) async fn start(
    params: StartParams,
    sink: Arc<dyn Sink>,
) -> Result<Box<dyn Backend>, EngineError> {
    let _ = (params, sink);
    Err(EngineError::Unsupported(
        "OpenCode 1.x native backend".into(),
    ))
}

pub(crate) async fn probe(params: ProbeParams) -> Result<ProbeReport, EngineError> {
    probe::probe(params).await
}

pub(crate) async fn generate_text(params: TextParams) -> Result<serde_json::Value, EngineError> {
    text_generation::generate(params).await
}
