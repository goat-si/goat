//! Native fork: one short-lived `muse serve` answers `session/fork`. Muse copies the source session's completed
//! turns (through `cutPoint.lastTurnId` when the fork starts from an earlier turn) into a new session, which
//! the host resumes later like any other. No prompt is sent.
//!
//! `Unsupported` is answered only when no session can have been created, so the host's portable fork is a safe
//! fallback. Once the request is out, a lost answer leaves the outcome open and is a `Transport` error.

use std::time::Duration;

use goat2_contracts::{EngineDriver, EngineRef};
use goat2_engine_api::agent_memory_limit::MemoryLimit;
use goat2_engine_api::{EngineError, NativeForkSpec};
use serde_json::{Map, Value, json};

use super::launch::{MuseLaunch, ServeMode, spawn_and_initialize};
use super::wire::{CommandOptions, MspError};

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(8);
const FORK_TIMEOUT: Duration = Duration::from_secs(10);

/// Error kinds Muse answers before it creates anything.
const NOTHING_CREATED: [&str; 14] = [
    "methodNotFound",
    "invalidParams",
    "invalidRequest",
    "notInitialized",
    "capabilityRequired",
    "experimentalRequired",
    "sessionNotFound",
    "sessionInUse",
    "sessionAmbiguous",
    "sessionNotLoaded",
    "forkBoundaryInvalid",
    "commandRejected",
    "overloaded",
    "backpressured",
];

fn unsupported(reason: impl std::fmt::Display) -> EngineError {
    EngineError::Unsupported(format!("fork: {reason}"))
}

fn fork_error(error: &MspError) -> EngineError {
    let nothing_sent = matches!(
        error,
        MspError::SendRefused | MspError::NotSent(_) | MspError::Cancelled | MspError::Size(_)
    );
    if nothing_sent
        || error
            .kind()
            .is_some_and(|kind| NOTHING_CREATED.contains(&kind))
    {
        return unsupported(error);
    }
    EngineError::Transport(format!("fork: {error}"))
}

pub(super) async fn fork_session(spec: NativeForkSpec) -> Result<EngineRef, EngineError> {
    let is_muse =
        |driver: &EngineDriver, id: &str| *driver == EngineDriver::Muse && !id.trim().is_empty();
    if !is_muse(&spec.source.driver, &spec.source.id) {
        return Err(unsupported("the source is not a Muse session"));
    }
    if let Some(turn) = &spec.source_turn
        && !is_muse(&turn.driver, &turn.id)
    {
        return Err(unsupported("the source turn is not a Muse turn"));
    }
    let launch = MuseLaunch::from_spec(spec.target_instance.launch.as_ref())
        .with_cwd(Some(spec.target_engine.cwd.clone().into()));
    // Session logging stays on: the new session is its log.
    let host = spawn_and_initialize(
        &launch,
        ServeMode::ReadOnly {
            session_logging: true,
        },
        MemoryLimit::Own,
        INITIALIZE_TIMEOUT,
    )
    .await
    .map_err(unsupported)?;
    let mut params = Map::new();
    params.insert("sessionId".into(), json!(spec.source.id));
    params.insert("excludeItems".into(), json!(true));
    if let Some(turn) = &spec.source_turn {
        params.insert("cutPoint".into(), json!({ "lastTurnId": turn.id }));
    }
    let answer = host
        .client
        .command("session/fork", params, CommandOptions::once(FORK_TIMEOUT))
        .await;
    // The ending host releases its hold on the new session, which the target thread resumes next.
    host.close().await;
    let answer = answer.map_err(|error| fork_error(&error))?;
    let id = answer
        .pointer("/session/sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != spec.source.id)
        .ok_or_else(|| {
            EngineError::Transport("fork: Muse answered session/fork without a new session".into())
        })?;
    Ok(EngineRef {
        driver: EngineDriver::Muse,
        id: id.to_string(),
    })
}
