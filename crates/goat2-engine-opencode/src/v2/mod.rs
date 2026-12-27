//! OpenCode 2.x: ported from `apps/engine-helper/src/engines/opencode2/`.
//!
//! The three entry points below are the seam the core calls ([crate::seam]). [start] opens the
//! runtime ([runtime]) and drives one native session ([session], session.ts); `probe` and
//! `generate_text` run the standalone probe ([probe], probe.ts) and the one-shot generation
//! ([text_generation], textGeneration.ts) over [runtime].

use std::sync::Arc;

use goat2_engine_api::EngineError;

use crate::seam::{Backend, ProbeParams, ProbeReport, Sink, StartParams, TextParams};

mod attachments;
mod capabilities;
mod collate;
mod config_content;
mod events;
mod fork;
mod forms;
mod goat_entry;
mod model_ref;
mod permissions;
mod probe;
mod project;
mod runtime;
mod sdk_call;
mod session;
#[cfg(test)]
mod test_support;
mod text_generation;
mod timing;
mod usage;
mod usage_limits;

pub(crate) use fork::fork;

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
    let runtime = runtime::connect(options, runtime::classify)
        .await
        .map_err(EngineError::StartFailed)?;
    sink.add_secrets(&runtime.redaction_secrets());
    let session = session::Session::from_runtime(runtime, params, sink, timing::delay()).await?;
    Ok(Box::new(session))
}

/// probe.ts `probeOpenCode2` as the index.ts dispatch calls it (index.ts:191-198): with the
/// generation the dispatch already selected (no second `--version`) and the 25-second budget
/// counted from `started`, before that selection ran. (probe.ts's own `selectBinary` fallback is
/// [probe::probe] with no selection; only its tests use it.)
pub(crate) async fn probe(
    params: ProbeParams,
    selected: crate::select::Probed,
    started: tokio::time::Instant,
) -> Result<ProbeReport, EngineError> {
    let deps = probe::Deps {
        selected: Some(selected),
        started_at: Some(std::time::Duration::ZERO),
        clock: std::sync::Arc::new(probe::RealClock::since(started)),
        ..probe::Deps::default()
    };
    probe::probe(params, deps).await
}

/// textGeneration.ts `generateOpenCode2Text`.
pub(crate) async fn generate_text(params: TextParams) -> Result<serde_json::Value, EngineError> {
    text_generation::generate(params).await
}
