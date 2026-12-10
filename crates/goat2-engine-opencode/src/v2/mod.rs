//! OpenCode 2.x: ported from `apps/engine-helper/src/engines/opencode2/`.
//!
//! The three entry points below are the seam the core calls ([crate::seam]). [start] opens the
//! runtime ([runtime]) and drives one native session ([session]); probe and text generation are
//! the runtime slice's.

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

/// The runtime's version check: the 2.x generation and the exact version token.
fn classify(version: &str) -> Option<(bool, String)> {
    crate::select::classify_cli(version).map(|probed| {
        (
            probed.generation == crate::select::Generation::V2,
            probed.version,
        )
    })
}

/// Start (or resume) one thread's OpenCode 2 session: an owned server in the session's memory
/// scope (or the configured external one), its credentials registered for redaction, then the
/// native session (`session.ts:102-111` `create`).
pub(crate) async fn start(
    params: StartParams,
    sink: Arc<dyn Sink>,
) -> Result<Box<dyn Backend>, EngineError> {
    let options = runtime::Options {
        cwd: params.cwd.clone(),
        launch: params.launch.clone(),
        external: params.external.clone(),
        skill_dirs: params
            .skills
            .skill_dirs
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect(),
        session: true,
    };
    let runtime = runtime::connect(options, classify)
        .await
        .map_err(EngineError::StartFailed)?;
    sink.add_secrets(&runtime.server.redaction_secrets());
    let session = session::Session::from_runtime(runtime, params, sink, timing::delay()).await?;
    Ok(Box::new(session))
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
