//! Which handler a request path reaches: the public listener (`Server.ServeHTTP`, `relayserver.go:488-557`) and
//! the admin listener (`Server.AdminHandler`, `relayserver.go:420-445`). Shared so the core (P3-A), the tunnel
//! (P3-B), the policy endpoints (P3-C) and serving and the extensions (P3-D) agree on one table.
//!
//! The input is the request's decoded path, Go's `URL.Path` (percent escapes decoded, nothing cleaned): the core
//! decodes before it routes, so `/v1/node/a%2Fb` is a 404 as in Go and never a node id with an escape in it.
//! What the route leaves to its handler: the Host check against the public origin (it runs first, 421), refusing
//! the admin routes when `DisablePublicAdmin` is set and `/v2/tunnel/` when the tunnel is off (404), and the node
//! id check (400 `bad node id`).
//!
//! Owner: P3-0, then the P3-A integrator.

use crate::hooks::Role;

/// The handler a path reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route<'a> {
    /// `/healthz`: [`crate::contract::HEALTHZ_BODY`].
    Healthz,
    /// A revocation, owner-slot or entitlement-observe endpoint (P3-C).
    Admin(AdminRoute),
    /// `POST /v2/ws-ticket`: a single-use browser tunnel ticket (P3-C, `ws_ticket.go`).
    WsTicket,
    /// `/v1/account-room/<room>` (P3-D, `accountroom.go`); the room id is checked by its handler.
    AccountRoom(&'a str),
    /// Any path under `/v1/push/` (P3-D, `push_http.go`), whole.
    Push(&'a str),
    /// `/v1/node/<id>`, `/v1/client/<id>` or `/v2/tunnel/<id>` (`parseRoute`); the id may be empty or invalid.
    Socket { role: Role, node_id: &'a str },
    /// Anything else: 404 `not found`.
    NotFound,
}

/// The administrative endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminRoute {
    /// `/entitlement/observe`, on the admin listener only.
    EntitlementObserve,
    /// `/revocations/push`.
    RevocationsPush,
    /// `/revocations/stream`.
    RevocationsStream,
    /// `/owner-slot/claim`.
    OwnerSlotClaim,
    /// `/owner-slot/transfer`.
    OwnerSlotTransfer,
    /// `/owner-slot`.
    OwnerSlot,
}

const ACCOUNT_ROOM_PREFIX: &str = "/v1/account-room/";
const PUSH_PREFIX: &str = "/v1/push/";

/// The public listener's table, in Go's order: exact paths, then the account room (`^/v1/account-room/([^/]+)$`),
/// then the push prefix, then the socket routes.
pub fn public(path: &str) -> Route<'_> {
    match path {
        "/healthz" => return Route::Healthz,
        "/revocations/push" => return Route::Admin(AdminRoute::RevocationsPush),
        "/revocations/stream" => return Route::Admin(AdminRoute::RevocationsStream),
        "/owner-slot/claim" => return Route::Admin(AdminRoute::OwnerSlotClaim),
        "/owner-slot/transfer" => return Route::Admin(AdminRoute::OwnerSlotTransfer),
        "/owner-slot" => return Route::Admin(AdminRoute::OwnerSlot),
        "/v2/ws-ticket" => return Route::WsTicket,
        _ => {}
    }
    if let Some(room) = path.strip_prefix(ACCOUNT_ROOM_PREFIX)
        && !room.is_empty()
        && !room.contains('/')
    {
        return Route::AccountRoom(room);
    }
    if path.starts_with(PUSH_PREFIX) {
        return Route::Push(path);
    }
    socket(path).unwrap_or(Route::NotFound)
}

/// The admin listener's table (`AdminHandler`): `/healthz`, the admin endpoints including
/// `/entitlement/observe`, and 404 for everything else, sockets included.
pub fn admin(path: &str) -> Route<'_> {
    match path {
        "/healthz" => Route::Healthz,
        "/entitlement/observe" => Route::Admin(AdminRoute::EntitlementObserve),
        "/revocations/push" => Route::Admin(AdminRoute::RevocationsPush),
        "/revocations/stream" => Route::Admin(AdminRoute::RevocationsStream),
        "/owner-slot/claim" => Route::Admin(AdminRoute::OwnerSlotClaim),
        "/owner-slot/transfer" => Route::Admin(AdminRoute::OwnerSlotTransfer),
        "/owner-slot" => Route::Admin(AdminRoute::OwnerSlot),
        _ => Route::NotFound,
    }
}

/// `parseRoute` (`relayserver.go:447-459`): the role and node id of a socket path. The id is whatever follows the
/// prefix, so it may be empty; it must not hold a `/`.
fn socket(path: &str) -> Option<Route<'_>> {
    [
        ("/v1/node/", Role::Node),
        ("/v1/client/", Role::Client),
        ("/v2/tunnel/", Role::Tunnel),
    ]
    .into_iter()
    .find_map(|(prefix, role)| {
        let id = path.strip_prefix(prefix)?;
        (!id.contains('/')).then_some(Route::Socket { role, node_id: id })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_paths_route_as_go_serve_http() {
        let cases: &[(&str, Route<'_>)] = &[
            ("/healthz", Route::Healthz),
            (
                "/revocations/push",
                Route::Admin(AdminRoute::RevocationsPush),
            ),
            (
                "/revocations/stream",
                Route::Admin(AdminRoute::RevocationsStream),
            ),
            (
                "/owner-slot/claim",
                Route::Admin(AdminRoute::OwnerSlotClaim),
            ),
            (
                "/owner-slot/transfer",
                Route::Admin(AdminRoute::OwnerSlotTransfer),
            ),
            ("/owner-slot", Route::Admin(AdminRoute::OwnerSlot)),
            ("/v2/ws-ticket", Route::WsTicket),
            // Only the admin listener serves the observe endpoint.
            ("/entitlement/observe", Route::NotFound),
            ("/v1/account-room/acct-1", Route::AccountRoom("acct-1")),
            // [^/]+ needs at least one character and no slash; neither falls through to a socket route.
            ("/v1/account-room/", Route::NotFound),
            ("/v1/account-room/a/b", Route::NotFound),
            ("/v1/push/register", Route::Push("/v1/push/register")),
            ("/v1/push/", Route::Push("/v1/push/")),
            ("/v1/push", Route::NotFound),
            (
                "/v1/node/abc",
                Route::Socket {
                    role: Role::Node,
                    node_id: "abc",
                },
            ),
            (
                "/v1/client/abc",
                Route::Socket {
                    role: Role::Client,
                    node_id: "abc",
                },
            ),
            (
                "/v2/tunnel/abc",
                Route::Socket {
                    role: Role::Tunnel,
                    node_id: "abc",
                },
            ),
            // An empty id still routes; the handler answers 400 bad node id.
            (
                "/v1/node/",
                Route::Socket {
                    role: Role::Node,
                    node_id: "",
                },
            ),
            ("/v1/node/a/b", Route::NotFound),
            ("/v1/node", Route::NotFound),
            ("/v2/client/abc", Route::NotFound),
            ("/", Route::NotFound),
            ("", Route::NotFound),
        ];
        for (path, want) in cases {
            assert_eq!(public(path), *want, "{path}");
        }
    }

    #[test]
    fn admin_listener_serves_only_health_and_admin_endpoints() {
        assert_eq!(admin("/healthz"), Route::Healthz);
        assert_eq!(
            admin("/entitlement/observe"),
            Route::Admin(AdminRoute::EntitlementObserve)
        );
        assert_eq!(admin("/owner-slot"), Route::Admin(AdminRoute::OwnerSlot));
        for path in [
            "/v1/node/abc",
            "/v2/ws-ticket",
            "/v1/push/register",
            "/v1/account-room/a",
        ] {
            assert_eq!(admin(path), Route::NotFound, "{path}");
        }
    }
}
