//! Who may call the port for agents while the Vault fence is on.

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use goat2_host_core::core::Host;

/// `routes` for that port.
pub fn only_agents(routes: Router, host: Host) -> Router {
    routes.layer(from_fn_with_state(host, refuse_outside_programs))
}

/// Refuse the token of a program outside GOAT. Such a program keeps its token where agents can read it, and calls the main port,
/// which agents behind the fence cannot reach. With that token here an agent would be somebody without a fence.
async fn refuse_outside_programs(
    State(host): State<Host>,
    request: Request,
    next: Next,
) -> Response {
    let is_on = goat2_engine_api::vault_fence::active().is_some();
    let sent = request.headers().get(header::AUTHORIZATION);
    let token = sent
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .map(|(_, token)| token.trim());
    if is_on && token.is_some_and(|token| host.is_outside_program(token)) {
        let why = "While the Vault fence is on, programs outside GOAT use its main address.";
        return (StatusCode::FORBIDDEN, why).into_response();
    }
    next.run(request).await
}
