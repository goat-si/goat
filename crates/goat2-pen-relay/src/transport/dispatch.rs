//! HTTP/admin/public routing, WebSocket upgrade handling, socket lifecycle runner, and shutdown close for
//! [`Core`] (split from `transport/server.rs`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::wire;
use hyper::body::Incoming;
use hyper::upgrade::OnUpgrade;
use hyper::{Request, Response, StatusCode};
use tokio::sync::watch;

use super::http::{
    bad_request, decode_path, healthz, http_error, not_found, query_get, request_host,
    switching_protocols, verify_client_request, wants_websocket,
};
use super::server::{Core, HandlerGuard};
use super::socket::{self, ConnWriter};
use crate::budget::OutQueue;
use crate::contract::CODE_TRY_AGAIN_LATER;
use crate::extensions::EntitlementGate;
use crate::extensions::account_room::{AccountRoomHost, serve_account_room};
use crate::extensions::push::http::serve_push;
use crate::hooks::Role;
use crate::policy::admission::{
    CloseRefusal, HttpRefusal, REASON_ENTITLEMENT_REQUIRED, SocketJwt, UplinkRefusal,
};
use crate::policy::entitlement::{Entitlement, extract_entitlement_token};
use crate::policy::proxy::client_source_key;
use crate::policy::route_auth::check_uplink_route_token;
use crate::policy::ws_ticket::WS_TUNNEL_SUBPROTOCOL;
use crate::room::Sock;
use crate::route::{self, AdminRoute, Route};
use crate::service::{Body, Peer};

impl Core {
    /// Whether the request's Host names the public origin (`hostMatches`).
    fn host_matches(&self, host: &str) -> bool {
        let origin = &self.transport.public_origin;
        let scheme = origin.split_once("://").map_or(origin.as_str(), |(s, _)| s);
        wire::relay_origin(&format!("{scheme}://{host}")).is_ok_and(|o| &o == origin)
    }

    /// The origin an uplink or extension signs (`requestOrigin`).
    pub(crate) fn request_origin_for_host(&self, host: &str, tls: bool) -> String {
        if !self.transport.public_origin.is_empty() {
            return self.transport.public_origin.clone();
        }
        if host.is_empty() {
            return String::new();
        }
        let scheme = if tls { "wss" } else { "ws" };
        wire::relay_origin(&format!("{scheme}://{host}")).unwrap_or_default()
    }

    fn request_origin<B>(&self, req: &Request<B>, tls: bool) -> String {
        self.request_origin_for_host(&request_host(req), tls)
    }

    /// `AdminHandler`: `/healthz`, `/entitlement/observe`, `/revocations/*`, `/owner-slot*`.
    pub(super) async fn serve_admin(
        self: Arc<Self>,
        req: Request<Incoming>,
        _peer: Peer,
    ) -> Response<Body> {
        let Some(path) = decode_path(req.uri().path()) else {
            return bad_request();
        };
        match route::admin(&path) {
            Route::Healthz => healthz(),
            Route::Admin(route) => self.dispatch_admin(route, req).await,
            _ => not_found(),
        }
    }

    async fn dispatch_admin(
        self: Arc<Self>,
        route: AdminRoute,
        req: Request<Incoming>,
    ) -> Response<Body> {
        match route {
            AdminRoute::EntitlementObserve => self.observe.handle(&self.env.policy, &req),
            AdminRoute::RevocationsPush => {
                self.env
                    .policy
                    .handle_revocation_push(req, self.as_ref())
                    .await
            }
            AdminRoute::RevocationsStream => self.env.policy.handle_revocation_stream(&req),
            AdminRoute::OwnerSlotClaim => {
                self.env
                    .policy
                    .handle_owner_slot_claim(req, self.as_ref())
                    .await
            }
            AdminRoute::OwnerSlotTransfer => {
                self.env
                    .policy
                    .handle_owner_slot_transfer(req, self.as_ref())
                    .await
            }
            AdminRoute::OwnerSlot => self.env.policy.handle_owner_slot_get(&req),
        }
    }

    /// `ServeHTTP`.
    pub(super) async fn serve_public(
        self: Arc<Self>,
        req: Request<Incoming>,
        peer: Peer,
    ) -> Response<Body> {
        if !self.transport.public_origin.is_empty() && !self.host_matches(&request_host(&req)) {
            return http_error(StatusCode::MISDIRECTED_REQUEST, "misdirected request", &[]);
        }
        let Some(path) = decode_path(req.uri().path()) else {
            return bad_request();
        };
        match route::public(&path) {
            Route::Healthz => healthz(),
            Route::Admin(route) => {
                if self.disable_public_admin {
                    return not_found();
                }
                self.dispatch_admin(route, req).await
            }
            Route::WsTicket => {
                let origin = self.request_origin(&req, peer.tls);
                self.env.policy.handle_ws_ticket(req, peer, &origin).await
            }
            Route::AccountRoom(id) => {
                let id = id.to_owned();
                let host: Arc<dyn AccountRoomHost> = Arc::clone(&self) as Arc<dyn AccountRoomHost>;
                let gate: Arc<dyn EntitlementGate> = Arc::clone(&self) as Arc<dyn EntitlementGate>;
                serve_account_room(&self.account_rooms, host, gate, req, peer, &id).await
            }
            Route::Push(_) => serve_push(self.push.as_ref(), self.as_ref(), req, peer).await,
            Route::Socket { role, node_id } => {
                let node_id = node_id.to_owned();
                self.serve_socket(req, peer, role, node_id)
            }
            Route::NotFound => not_found(),
        }
    }

    fn serve_socket(
        self: Arc<Self>,
        mut req: Request<Incoming>,
        peer: Peer,
        role: Role,
        node_id: String,
    ) -> Response<Body> {
        if role == Role::Tunnel && !self.env.tunnel.enable_v2 {
            return not_found();
        }
        if !valid_node_id(&node_id) {
            return http_error(StatusCode::BAD_REQUEST, "bad node id", &[]);
        }
        let origin = self.request_origin(&req, peer.tls);
        let (ent, offered_pen_v2, reject): (Option<Entitlement>, bool, Option<CloseRefusal>) =
            if role == Role::Node {
                match self
                    .env
                    .policy
                    .verify_uplink_entitlement(req.headers(), &origin, &node_id)
                {
                    Ok(ent) => (ent, false, None),
                    Err(UplinkRefusal::Http { status, reason }) => {
                        if reason == REASON_ENTITLEMENT_REQUIRED && wants_websocket(req.headers()) {
                            self.count_entitlement(role, false);
                        }
                        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                        return http_error(status, reason, &[]);
                    }
                    Err(UplinkRefusal::Close(c)) => (None, false, Some(c)),
                }
            } else {
                let auth = self.env.policy.verify_client_or_tunnel_auth(
                    req.headers(),
                    req.uri().query(),
                    role,
                    &node_id,
                    &origin,
                );
                match auth.result {
                    Ok(ent) => (ent, auth.offered_pen_v2, None),
                    Err(c) => (None, auth.offered_pen_v2, Some(c)),
                }
            };
        if !wants_websocket(req.headers()) {
            return http_error(
                StatusCode::UPGRADE_REQUIRED,
                "websocket upgrade required",
                &[],
            );
        }
        let subproto = (role == Role::Tunnel && offered_pen_v2).then_some(WS_TUNNEL_SUBPROTOCOL);
        let ip = client_source_key(self.env.policy.config(), peer.remote, req.headers());
        if let Some(c) = reject {
            let Some((k, _, handler)) = self.reserve(
                &node_id,
                &ip,
                role,
                false,
                false,
                SocketJwt::default(),
                None,
                None,
            ) else {
                return too_many();
            };
            let count_req = c.reason == REASON_ENTITLEMENT_REQUIRED;
            return self
                .accept_and_close(&mut req, k, handler, c.code, c.reason, subproto, count_req);
        }
        let jwt = match self.env.policy.check_upgrade_jwt(
            req.headers(),
            &node_id,
            ent.as_ref(),
            self.as_ref(),
        ) {
            Ok(j) => j,
            Err(HttpRefusal { status, reason }) => {
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                return http_error(status, reason, &[]);
            }
        };
        let route_token_hash = if role == Role::Node {
            let active = self.active_route_token_hash(&node_id);
            match check_uplink_route_token(
                req.headers(),
                self.env.policy.config().require_route_token,
                ent.as_ref(),
                active,
            ) {
                Ok(h) => h,
                Err(HttpRefusal { status, reason }) => {
                    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                    return http_error(status, reason, &[]);
                }
            }
        } else {
            None
        };
        let control = matches!(role, Role::Client | Role::Tunnel)
            && query_get(req.uri().query(), wire::CHANNEL_PARAM) == wire::CHANNEL_CONTROL
            && self.env.policy.control_channel(ent.as_ref());
        let had_ent_token = !extract_entitlement_token(req.headers()).is_empty();
        let ent = ent.map(Arc::new);
        let Some((k, victim, handler)) = self.reserve(
            &node_id,
            &ip,
            role,
            control,
            role == Role::Node,
            jwt,
            ent,
            route_token_hash,
        ) else {
            return too_many();
        };
        if let Some(v) = victim {
            self.evict(&v);
        }
        if self.memory.as_ref().is_some_and(|m| m.tight()) {
            return self.accept_and_close(
                &mut req,
                k,
                handler,
                CODE_TRY_AGAIN_LATER,
                "busy",
                subproto,
                false,
            );
        }
        let key = match verify_client_request(&req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                drop(handler);
                return *refused;
            }
        };
        let upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(Arc::clone(&self).run_socket(upgrade, k, handler, origin, had_ent_token));
        switching_protocols(&key, subproto)
    }

    /// Upgrades only to close with `code` and `reason`, holding the socket's reservation meanwhile.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Go's websocket.Accept + Close refusal path"
    )]
    fn accept_and_close(
        self: Arc<Self>,
        req: &mut Request<Incoming>,
        k: Arc<Sock>,
        handler: HandlerGuard,
        code: u16,
        reason: &'static str,
        subproto: Option<&'static str>,
        count_entitlement_required: bool,
    ) -> Response<Body> {
        let key = match verify_client_request(req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                drop(handler);
                return *refused;
            }
        };
        let upgrade = hyper::upgrade::on(req);
        tokio::spawn(async move {
            if let Ok(upgraded) = upgrade.await {
                if count_entitlement_required {
                    self.count_entitlement(k.role, false);
                }
                socket::close_with(upgraded, k.budget.clone(), code, reason).await;
            }
            self.unreserve(&k);
            drop(handler);
        });
        switching_protocols(&key, subproto)
    }

    /// The socket's life once upgraded: join its room, run its protocol, then give back what it held.
    async fn run_socket(
        self: Arc<Self>,
        upgrade: OnUpgrade,
        k: Arc<Sock>,
        handler: HandlerGuard,
        origin: String,
        had_ent_token: bool,
    ) {
        let Ok(upgraded) = upgrade.await else {
            self.unreserve(&k);
            drop(handler);
            return;
        };
        if k.initial_ent.is_none()
            && !self.env.policy.entitlement_required()
            && self.env.policy.entitlements().is_some()
            && !had_ent_token
        {
            self.count_entitlement(k.role, true);
        }
        let (conn, mut reader) = socket::open(upgraded, k.budget.clone(), Arc::clone(&k.abort));
        let (reader_done, reader_done_rx) = watch::channel(false);
        let hooks = Arc::clone(&self.env.hooks);
        let role = k.role;
        let out = OutQueue::start(
            Box::new(ConnWriter::new(conn, reader_done_rx)),
            Arc::clone(&k.abort),
            self.env.limits.write_timeout,
            Some(k.budget.clone()),
            Some(Box::new(move || hooks.on_write_failed(role))),
        );
        let (room, closing, competing_owner) = self.join(&k);
        room.join(Arc::clone(&k), Arc::clone(&out));
        let (evicted, pending_kick) = self.publish_room(&k, &room);
        self.hooks().on_socket_start(&k.node_id, k.role, k.control);
        if closing {
            k.abort.abort();
        }
        let recheck = pending_kick.or_else(|| {
            self.env.policy.recheck_joined(
                &k.node_id,
                k.initial_ent.as_deref(),
                &k.jwt,
                competing_owner,
            )
        });
        let handle = if let Some(code) = recheck {
            room.close_joined(k.id, code);
            false
        } else {
            match k.role {
                Role::Node => {
                    room.accept_uplink(k.id, origin);
                    if evicted {
                        room.fail_open(k.id, wire::close_code::CAPS);
                    }
                    true
                }
                Role::Tunnel => room.accept_tunnel(k.id),
                Role::Client => room.accept_client(k.id),
            }
        };
        socket::read_loop(&room, &k, &mut reader, handle).await;
        reader_done.send_replace(true);
        out.wait().await;
        let left = room.leave(k.id);
        self.release(&k);
        // After release, so a slow traffic log never holds the socket's caps (relayserver.go:773-780).
        if k.role == Role::Client
            && let Some(member) = left
        {
            room.finish_client_tally(member);
        }
        drop(handler);
        self.hooks().on_socket_done(&k.node_id, k.role);
    }

    /// `Close`: idempotent and cancellation-safe. Starts the shutdown task once and makes every concurrent or
    /// subsequent caller wait until drain and traffic-log flush finish; cancelling one caller's future cannot
    /// abandon shutdown for others, and if the owning runtime terminates a shutdown worker prematurely, a later
    /// caller recovers and drives shutdown to completion.
    pub(super) async fn close(self: Arc<Self>) {
        loop {
            let mut rx = {
                let mut guard = self.close_wait.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = guard.as_ref() {
                    existing.clone()
                } else {
                    let (tx, rx) = watch::channel(false);
                    *guard = Some(rx.clone());
                    let core = Arc::clone(&self);
                    tokio::spawn(async move {
                        core.run_close().await;
                        let _ = tx.send(true);
                    });
                    rx
                }
            };
            if rx.wait_for(|&done| done).await.is_ok() {
                return;
            }
            // The shutdown worker's sender was dropped before sending `true` (e.g. its runtime shut down).
            // Clear the dead receiver if nobody else replaced it and retry shutdown on this runtime.
            let mut guard = self.close_wait.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|cur| cur.same_channel(&rx)) {
                *guard = None;
            }
        }
    }

    /// Runs the single shutdown sequence: stop revocation streams, refuse new sockets, mark open sessions
    /// going-away, abort every socket and account room, wait up to `WriteTimeout` for handlers when logging
    /// traffic, then flush and stop the traffic log.
    async fn run_close(self: Arc<Self>) {
        self.env.policy.close();
        let all: Vec<Arc<Sock>> = {
            let mut st = self.lock();
            st.closing = true;
            st.socks.values().map(|e| Arc::clone(&e.sock)).collect()
        };
        if self.env.traffic_enabled {
            for k in &all {
                if let Some(rm) = k.room.get() {
                    rm.note_going_away(k.id);
                }
            }
        }
        for k in &all {
            k.abort.abort();
        }
        self.account_rooms.close();
        if self.env.traffic_enabled {
            let timeout = self.env.limits.write_timeout;
            let _ = tokio::time::timeout(timeout, async {
                loop {
                    let notified = self.handlers_done.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if self.handlers.load(Ordering::Acquire) == 0 {
                        return;
                    }
                    notified.await;
                }
            })
            .await;
            let core = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || {
                core.env
                    .traffic
                    .stop(timeout, &|| core.collect_all_live_bytes());
            })
            .await;
        }
    }
}

fn too_many() -> Response<Body> {
    http_error(StatusCode::TOO_MANY_REQUESTS, "too many sockets", &[])
}
