//! Host half of `remote_update_dispatch` (PART_HOT Wave 2 W2-mesh, split file). The dispatcher moved to
//! goat2-host-mesh and is re-exported here, so `crate::remote_update_dispatch::...` keeps resolving;
//! only [router], which reads the `Host`, stays in the facade.

pub use goat2_host_mesh::remote_update_dispatch::*;

use std::sync::Arc;

use axum::Router;

use crate::core::Host;

/// Mounts the authenticated local Host HTTP/WS remote-update endpoints on the host server.
pub fn router(host: Host) -> Router {
    let ui_token = host.options().ui_token.clone();
    let coordinator = host.remote_update();
    let host_for_exec = host.clone();
    let executor_provider: ExecutorProvider =
        Arc::new(move || host_for_exec.remote_update_executor());
    let host_for_check = host.clone();
    let non_owner_token_check: NonOwnerTokenCheck = Arc::new(move |token: &str| {
        host_for_check
            .inner
            .tokens
            .lock()
            .expect("tokens")
            .contains_key(token)
    });
    router_with_executor_provider(
        ui_token,
        coordinator,
        executor_provider,
        Some(non_owner_token_check),
    )
}
