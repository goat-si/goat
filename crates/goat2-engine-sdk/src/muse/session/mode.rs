//! Runtime mode and model changes inside a running session.

use std::sync::Arc;

use goat2_contracts::{ModelSelection, RuntimeMode};
use serde_json::{Map, Value, json};

use super::Inner;
use crate::muse::wire::MspError;

/// helper/session.rs `safe_runtime_mode`.
pub(super) fn safe_mode(mode: &RuntimeMode) -> RuntimeMode {
    match mode {
        RuntimeMode::Unknown(_) => RuntimeMode::ApprovalRequired,
        mode => mode.clone(),
    }
}

/// The MSP approval mode of a runtime mode. `onRequest` runs what the sandbox allows and asks for the rest,
/// as Codex does for the same two modes.
pub(super) fn approval_mode(mode: &RuntimeMode) -> &'static str {
    match mode {
        RuntimeMode::FullAccess => "allowAll",
        RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto => "onRequest",
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_) => "promptUnmatched",
    }
}

pub(super) enum ModeError {
    /// `--disable-sandbox` is a launch flag: full access starts and ends with a process.
    NeedsNewProcess,
    /// The mode in effect is not known to be the wanted one.
    Failed(MspError),
}

/// The right to change mode and model. A start holds it until Muse admitted its turn, so no other change
/// gets between the turn's settings and the turn.
pub(super) type ConfigGuard<'a> = tokio::sync::MutexGuard<'a, ()>;

/// Put `mode` in effect. The session keeps its old mode unless Muse confirmed the new one.
pub(super) async fn sync_mode(
    inner: &Arc<Inner>,
    mode: &RuntimeMode,
    _config: &ConfigGuard<'_>,
) -> Result<(), ModeError> {
    let wanted = safe_mode(mode);
    let approval = approval_mode(&wanted);
    let change = {
        let mut state = inner.lock();
        let crosses =
            (wanted == RuntimeMode::FullAccess) != (state.runtime_mode == RuntimeMode::FullAccess);
        state.needs_new_process = crosses;
        if crosses {
            return Err(ModeError::NeedsNewProcess);
        }
        let change = state.mode_unconfirmed || approval != approval_mode(&state.runtime_mode);
        // Until Muse answers: a caller that stops waiting leaves the outcome open.
        state.mode_unconfirmed = change;
        change
    };
    if change {
        let mut params = Map::new();
        params.insert("mode".into(), json!(approval));
        let answer = inner
            .command("session/setApprovalMode", params, None, None)
            .await
            .map_err(ModeError::Failed)?;
        let effective = answer
            .pointer("/effectiveMode/mode")
            .and_then(Value::as_str);
        if effective.is_some_and(|effective| effective != approval) {
            return Err(ModeError::Failed(MspError::Protocol(
                "Muse kept another approval mode".into(),
            )));
        }
    }
    let mut state = inner.lock();
    state.runtime_mode = wanted;
    state.mode_unconfirmed = false;
    Ok(())
}

/// Make `selection` the model of the next model calls.
pub(super) async fn sync_model(
    inner: &Arc<Inner>,
    selection: &ModelSelection,
    _config: &ConfigGuard<'_>,
) -> Result<(), MspError> {
    {
        let mut state = inner.lock();
        if state.model == selection.model {
            return Ok(());
        }
        // Unknown until Muse answers.
        state.model.clear();
    }
    let mut params = Map::new();
    params.insert(
        "model".into(),
        json!({ "modelId": selection.model, "providerId": inner.config.provider_id }),
    );
    inner
        .command("session/setModel", params, None, None)
        .await?;
    inner.lock().model = selection.model.clone();
    Ok(())
}
