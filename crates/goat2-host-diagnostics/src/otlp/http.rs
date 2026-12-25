//! One span per HTTP request: method, route template and status. Never the path, query, headers or body.

use axum::Router;
use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument as _;

pub(super) const SPAN: &str = "http.server.request";
pub(super) const METHOD: &str = "http.request.method";
pub(super) const ROUTE: &str = "http.route";
pub(super) const STATUS: &str = "http.response.status_code";
pub(super) const METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH",
];
/// A method the client made up.
pub(super) const OTHER_METHOD: &str = "_OTHER";
/// A request no route of the host takes.
pub(super) const UNMATCHED_ROUTE: &str = "unmatched";

/// `router` with a span around each request while this process exports, else `router` itself.
pub fn traced(router: Router) -> Router {
    if super::is_on() {
        with_spans(router)
    } else {
        router
    }
}

pub(super) fn with_spans(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(span))
}

/// The span ends with the response's head, so a stream or a WebSocket counts its start only.
async fn span(request: Request, next: Next) -> Response {
    let method = METHODS
        .iter()
        .find(|known| **known == request.method().as_str())
        .unwrap_or(&OTHER_METHOD);
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or(UNMATCHED_ROUTE, MatchedPath::as_str);
    // The names are SPAN, METHOD, ROUTE and STATUS: the macro takes literals only.
    let span = tracing::info_span!(
        target: "goat2_host::http",
        "http.server.request",
        "http.request.method" = method,
        "http.route" = route,
        "http.response.status_code" = tracing::field::Empty,
    );
    let response = next.run(request).instrument(span.clone()).await;
    span.record(STATUS, response.status().as_u16());
    response
}
