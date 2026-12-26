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

/// Put `mode` in effect. The session keeps its old mode unless Muse confirmed the new one.
pub(super) async fn sync_mode(inner: &Arc<Inner>, mode: &RuntimeMode) -> Result<(), ModeError> {
    let wanted = safe_mode(mode);
    let _one_at_a_time = inner.config_lock.lock().await;
    let current = {
        let mut state = inner.lock();
        let crosses =
            (wanted == RuntimeMode::FullAccess) != (state.runtime_mode == RuntimeMode::FullAccess);
        state.needs_new_process = crosses;
        if crosses {
            return Err(ModeError::NeedsNewProcess);
        }
        state.runtime_mode.clone()
    };
    let approval = approval_mode(&wanted);
    if approval != approval_mode(&current) {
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
    inner.lock().runtime_mode = wanted;
    Ok(())
}

/// Make `selection` the model of the next model calls.
pub(super) async fn sync_model(
    inner: &Arc<Inner>,
    selection: &ModelSelection,
) -> Result<(), MspError> {
    let _one_at_a_time = inner.config_lock.lock().await;
    if inner.lock().model == selection.model {
        return Ok(());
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
