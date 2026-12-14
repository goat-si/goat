//! Child interaction mode and Plan support checks for child threads; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// GOAT 1 resolveInteractionMode, OrchestratorMcpService.ts:443-455.
pub fn child_interaction_mode(
    parent_plan: bool,
    requested: Option<goat2_contracts::ChildInteractionMode>,
    action: &str,
) -> Result<goat2_contracts::ProviderInteractionMode, Box<crate::api::SurfaceResult>> {
    use goat2_contracts::{ChildInteractionMode as Requested, ProviderInteractionMode as Mode};
    match requested {
        Some(Requested::Default) if parent_plan => {
            Err(Box::new(interaction_mode_escalation_denied_error(action)))
        }
        Some(Requested::Plan) => Ok(Mode::Plan),
        Some(Requested::Default) => Ok(Mode::Default),
        None | Some(Requested::Inherit) if parent_plan => Ok(Mode::Plan),
        None | Some(Requested::Inherit) => Ok(Mode::Default),
    }
}

pub async fn check_child_plan_support(
    host: &Host,
    selection: &goat2_contracts::ModelSelection,
    mode: &goat2_contracts::ProviderInteractionMode,
) -> Result<(), Box<crate::api::SurfaceResult>> {
    if matches!(mode, goat2_contracts::ProviderInteractionMode::Plan) {
        let waited = host
            .inner
            .providers
            .instance_plan_mode(
                host,
                &selection.instance_id,
                host.inner.opts.plan_mode_enabled,
            )
            .await;
        // A bounded wait that already refuses says why (a timed-out or failed status check).
        if !waited.supported {
            return Err(plan_unsupported(selection, waited.reason));
        }
    }
    check_child_plan_support_now(host, selection, mode)
}

fn plan_unsupported(
    selection: &goat2_contracts::ModelSelection,
    reason: Option<String>,
) -> Box<crate::api::SurfaceResult> {
    Box::new(crate::api::SurfaceResult::err(
        crate::api::ErrorCode::PermissionDenied,
        "not_allowed",
        format!(
            "Provider {} cannot run Plan mode: {}",
            selection.instance_id,
            reason.unwrap_or_else(|| "Plan mode is unsupported".into())
        ),
        false,
    ))
}

pub fn check_child_plan_support_now(
    host: &Host,
    selection: &goat2_contracts::ModelSelection,
    mode: &goat2_contracts::ProviderInteractionMode,
) -> Result<(), Box<crate::api::SurfaceResult>> {
    if let Err(reason) = goat2_host_ports::bot::models::validate_persistence(
        host.inner.providers.current().as_deref(),
        selection,
    ) {
        return Err(Box::new(crate::api::SurfaceResult::err(
            crate::api::ErrorCode::InvalidRequest,
            "invalid_params",
            reason,
            false,
        )));
    }
    if matches!(mode, goat2_contracts::ProviderInteractionMode::Plan) {
        let support = host
            .inner
            .providers
            .instance_plan_mode_now(&selection.instance_id, host.inner.opts.plan_mode_enabled);
        if !support.supported {
            return Err(plan_unsupported(selection, support.reason));
        }
    }
    Ok(())
}
