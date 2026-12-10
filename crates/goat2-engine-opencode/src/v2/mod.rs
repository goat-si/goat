//! OpenCode 2.x: ported from `apps/engine-helper/src/engines/opencode2/`.
//!
//! The three entry points below are the seam the core calls ([crate::seam]). `start` is the
//! session port's; `probe` and `generate_text` run the standalone probe ([probe], probe.ts) and the
//! one-shot generation ([text_generation], textGeneration.ts) over [runtime].

use std::sync::Arc;

use goat2_engine_api::EngineError;

use crate::seam::{Backend, ProbeParams, ProbeReport, Sink, StartParams, TextParams};

mod attachments;
mod capabilities;
mod collate;
mod config_content;
mod events;
mod forms;
mod goat_entry;
mod model_ref;
mod permissions;
mod probe;
mod project;
mod runtime;
mod sdk_call;
#[cfg(test)]
mod test_support;
mod text_generation;
mod usage;
mod usage_limits;

pub(crate) async fn start(
    params: StartParams,
    sink: Arc<dyn Sink>,
) -> Result<Box<dyn Backend>, EngineError> {
    let _ = (params, sink);
    Err(EngineError::Unsupported(
        "OpenCode 2.x native backend".into(),
    ))
}

/// probe.ts `probeOpenCode2` standalone: it selects the generation itself and its 25-second budget
/// starts here.
pub(crate) async fn probe(params: ProbeParams) -> Result<ProbeReport, EngineError> {
    probe::probe(params, probe::Deps::default()).await
}

/// textGeneration.ts `generateOpenCode2Text`.
pub(crate) async fn generate_text(params: TextParams) -> Result<serde_json::Value, EngineError> {
    text_generation::generate(params).await
}
