//! apps/engine-helper/src/runtimeMode.ts.
use goat2_contracts::RuntimeMode;
/// apps/engine-helper/src/runtimeMode.ts:8: unknown modes never widen permissions.
pub(crate) fn known_runtime_mode(mode: &RuntimeMode) -> RuntimeMode {
    match mode {
        RuntimeMode::ApprovalRequired
        | RuntimeMode::AutoAcceptEdits
        | RuntimeMode::Auto
        | RuntimeMode::FullAccess => mode.clone(),
        _ => RuntimeMode::ApprovalRequired,
    }
}
