//! `secret.locate_peer_vault`: on which linked machine an item for a site is saved. It reads names and places only.

use super::*;

use goat2_host_ports::mcp::remote_vault::{LocatePeerVaultArgs, located};

pub(super) async fn handle_locate(host: &Host, args: Value) -> SurfaceResult {
    if crate::auth::active_outside_client().is_some() || crate::auth::active_remote_mcp().is_some()
    {
        return SurfaceResult::err(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "secret.locate_peer_vault needs an agent running inside a GOAT thread on this machine.",
            false,
        );
    }
    let args: LocatePeerVaultArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(err) => return invalid_params(err.to_string()),
    };
    let Some(origin) = crate::secrets::normalize_secret_origin(&args.origin) else {
        return invalid_params("origin must be an https URL or origin");
    };
    let reply = crate::mcp::remote_dispatch::locate_remote_vault_items(host, &origin).await;
    let mut out = located(&origin, &reply);
    crate::control::redact_host_value(host, &mut out);
    SurfaceResult::ok(out)
}
