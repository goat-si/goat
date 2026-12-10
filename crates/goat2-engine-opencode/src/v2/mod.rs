//! OpenCode OpenCode 2.x: ported from `apps/engine-helper/src/engines/opencode2/`.
//!
//! SCAFFOLD: the three entry points below are the seam the core calls ([crate::seam]); the
//! backend port replaces their bodies. They refuse until then, so nothing half-built runs.

use std::sync::Arc;

use goat2_engine_api::EngineError;

use crate::seam::{Backend, ProbeParams, ProbeReport, Sink, StartParams, TextParams};

mod attachments;
mod capabilities;
mod config_content;
mod events;
mod forms;
mod goat_entry;
mod model_ref;
mod permissions;
mod project;
mod runtime;
mod session;
#[cfg(test)]
mod test_support;
mod timing;
mod usage;

pub(crate) async fn start(
    params: StartParams,
    sink: Arc<dyn Sink>,
) -> Result<Box<dyn Backend>, EngineError> {
    let _ = (params, sink);
    Err(EngineError::Unsupported(
        "OpenCode 2.x native backend".into(),
    ))
}

pub(crate) async fn probe(params: ProbeParams) -> Result<ProbeReport, EngineError> {
    let _ = params;
    Err(EngineError::Unsupported("OpenCode 2.x native probe".into()))
}

pub(crate) async fn generate_text(params: TextParams) -> Result<serde_json::Value, EngineError> {
    let _ = params;
    Err(EngineError::Unsupported(
        "OpenCode 2.x native text generation".into(),
    ))
}
