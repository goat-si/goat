//! Placement admission of a remote start (split out of `task_create.rs`): every path that starts work on another
//! machine or accepts it here asks the target's placement ledger first.

use super::*;

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP and peer handlers' answer type (moved unchanged)
pub fn check_target_placement_admission(
    host: &Host,
    target_node_id: &str,
    placer: &str,
    correlation_id: &str,
) -> Result<(), SurfaceResult> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let key = goat2_fleet::admission::PlacementKey {
        owner_key: format!("placement:{placer}:{correlation_id}"),
        attempt: 1,
        issued_at_ms: now_ms,
        fence: 1,
    };
    let ctx = goat2_fleet::admission::AdmitContext {
        now_ms,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    if let goat2_fleet::admission::AdmitDecision::RefusedFenced(row) =
        crate::control::machine::admit_placement_for_host(
            host,
            target_node_id,
            None,
            key,
            placer,
            correlation_id,
            &ctx,
        )
        && let Some(refused) = row.refused
    {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            refused.classification(),
            refused.message(),
            false,
        ));
    }
    Ok(())
}

pub fn projects_unavailable(reason: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "projects_unavailable",
        format!("Projects service unavailable: {reason}"),
        false,
    )
}
