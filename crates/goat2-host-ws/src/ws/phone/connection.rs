//! Pen stream listener, WebSocket upgrade gate, `PhoneHello` handshake, and connection lifecycle.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::SinkExt;
use goat2_contracts::{HostFrame, MeshHello, limits};
use goat2_host_mesh::temp_web_sessions::TempWebAdmission;
use goat2_mesh::pen::ServiceClient;
use tokio::sync::mpsc;

use crate::ws::peer::PeerIo;
use crate::ws::{connection, phone_app};

use super::PhoneApp;
use super::auth::{
    PhoneAddr, PhoneDeliveryClient, delivery_admitted, delivery_session_grant,
    phone_hello_id_for_delivery,
};
use super::live_view::{phone_hello_for_live_view, phone_mesh_hello};
use super::session::{PhoneSession, SealTarget};

pub(super) struct AbortOnDrop(pub(super) tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct PhoneListener {
    rx: mpsc::Receiver<(PeerIo, PhoneDeliveryClient)>,
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PhoneListener>>
    for PhoneAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PhoneListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PhoneListener {
    type Io = PeerIo;
    type Addr = PhoneAddr;

    async fn accept(&mut self) -> (PeerIo, PhoneAddr) {
        match self.rx.recv().await {
            Some((io, client)) => (io, PhoneAddr(Arc::new(client))),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PhoneAddr> {
        Ok(PhoneAddr(Arc::new(PhoneDeliveryClient::Client(
            ServiceClient {
                id: String::new(),
                noise_pub: String::new(),
                account_verified: false,
            },
        ))))
    }
}

/// Serves paired phone streams (Pen `ServiceFrom::Client` deliveries) with [super::phone_router]
/// until dropped.
pub async fn serve_phones(streams: mpsc::Receiver<(PeerIo, ServiceClient)>, router: Router) {
    let (tx, rx) = mpsc::channel(128);
    let forward = tokio::spawn(async move {
        let mut streams = streams;
        while let Some((io, client)) = streams.recv().await {
            if tx
                .send((io, PhoneDeliveryClient::Client(client)))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let _abort = AbortOnDrop(forward);
    serve_phones_and_temp_web(rx, router).await;
}

/// Serves both paired phone (`ServiceFrom::Client`) and ephemeral temporary web
/// (`ServiceFrom::TemporaryWeb`) streams with [super::phone_router] until dropped.
pub async fn serve_phones_and_temp_web(
    streams: mpsc::Receiver<(PeerIo, PhoneDeliveryClient)>,
    router: Router,
) {
    let listener = PhoneListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PhoneAddr>(),
    )
    .await;
}

pub(super) async fn upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(client)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(rejection) = crate::phone_pairing::validate_origin(&headers) {
        tracing::warn!(
            phone = %client.log_id(),
            reason = rejection.reason(),
            "phone WebSocket upgrade rejected due to untrusted origin"
        );
        return rejection.into_response();
    }
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if headers.contains_key(axum::http::header::ORIGIN) {
        tracing::warn!(
            phone = %client.log_id(),
            "phone stream refused: browser Origin header is not allowed"
        );
        return StatusCode::FORBIDDEN.into_response();
    }
    if !delivery_admitted(&app.phones, &app.temp_web, &client, true) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((environment_id, label)) = crate::phone_pairing::phone_machine(app.host.as_ref())
    else {
        tracing::warn!(
            phone = %client.log_id(),
            "phone stream refused: this host's machine identity is not known yet"
        );
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| {
            Box::pin(phone_connection(socket, app, client, environment_id, label))
        })
}

fn build_phone_hello(
    app: &PhoneApp,
    client: &PhoneDeliveryClient,
    session: &PhoneSession,
) -> MeshHello {
    let mut hello = if client.is_temporary_web() {
        phone_mesh_hello()
    } else {
        let mut h = phone_hello_for_live_view(
            &app.services,
            app.options.push,
            app.host.serves_slack_channel(),
            app.mobile_live_view,
        );
        if app.host.live_access().is_some() {
            h.capabilities
                .push(goat2_contracts::LIVE_ACCESS_CAPABILITY.to_owned());
        }
        // Thread boards (ws/board.rs): read and watch with orchestration:read, act with operate.
        if app.host.board().is_some() {
            h.capabilities
                .push(goat2_contracts::BOARD_WS_CAPABILITY.to_owned());
            h.capabilities
                .push(goat2_contracts::BOARD_WS_V2_CAPABILITY.to_owned());
            h.capabilities
                .push(goat2_contracts::BOARD_RESOLVE_CAPABILITY.to_owned());
        }
        // This host decides phone alerts and sends them on this socket (phone_alert frames).
        // Temporary web sessions never receive them.
        if app.options.phone_alerts.is_some() {
            h.capabilities
                .push(goat2_contracts::PHONE_ALERTS_CAPABILITY.to_owned());
        }
        // Only a listed phone can ask for a key (push_seal.rs).
        let seals = app.options.phone_alerts.as_ref();
        if session.seal_phone().is_some() && seals.is_some_and(|hub| hub.seal_store().is_some()) {
            h.capabilities
                .push(goat2_contracts::PUSH_SEAL_CAPABILITY.to_owned());
        }
        h
    };
    if client.is_temporary_web() {
        hello
            .capabilities
            .push("temporary_web_read_only".to_owned());
    }
    if app.options.client_ws_zstd {
        hello
            .capabilities
            .push(goat2_contracts::CLIENT_WS_ZSTD_CAP.to_owned());
        hello
            .capabilities
            .push(goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP.to_owned());
    }
    hello
}

async fn close_socket_bounded(socket: &mut WebSocket) {
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
}

async fn phone_connection(
    mut socket: WebSocket,
    app: PhoneApp,
    client: Arc<PhoneDeliveryClient>,
    environment_id: String,
    label: String,
) {
    // Subscribe BEFORE checking membership or session state so a revocation or session close
    // racing with the WebSocket upgrade cannot be missed.
    let gate = app.gate.subscribe();
    let membership = app.phones.watch_membership();
    let temp_web_rev = app.temp_web.watch_revocations();
    if *gate.borrow() {
        close_socket_bounded(&mut socket).await;
        return;
    }
    let (guard, temp_guard) = match client.as_ref() {
        PhoneDeliveryClient::Client(c) if c.account_verified => (None, None),
        PhoneDeliveryClient::Client(c) => {
            let Some(guard) = app.phones.connect(&c.id, &c.noise_pub) else {
                close_socket_bounded(&mut socket).await;
                return;
            };
            (Some(guard), None)
        }
        PhoneDeliveryClient::TemporaryWeb(t) => {
            let adm = TempWebAdmission {
                session_id: t.session_id.clone(),
                noise_pub: t.noise_pub.clone(),
                origin: t.origin.clone(),
                browser_label: None,
                ip_region: None,
                approver_phone_id: t.approver_phone_id.clone(),
                expires_at_ms: i64::try_from(t.expires_at_ms).unwrap_or(0),
                idle_timeout_ms: i64::try_from(t.idle_timeout_ms).unwrap_or(0),
            };
            let Ok(temp_guard) = app.temp_web.connect(adm) else {
                close_socket_bounded(&mut socket).await;
                return;
            };
            (None, Some(temp_guard))
        }
    };
    let Some((trust_level, scopes)) = delivery_session_grant(&app.phones, &client) else {
        close_socket_bounded(&mut socket).await;
        return;
    };
    let push = if client.is_temporary_web() {
        None
    } else {
        app.services
            .push_target
            .as_ref()
            .and_then(|target| target())
    };
    let mut session = PhoneSession {
        client: client.clone(),
        phones: app.phones.clone(),
        temp_web: app.temp_web.clone(),
        membership,
        temp_web_rev,
        gate,
        mobile_live_view: app.mobile_live_view,
        seal_target: push.as_ref().map(|target| SealTarget {
            account_id: target.account_id.clone(),
            environment_id: environment_id.clone(),
        }),
        challenge: None,
        _guard: guard,
        _temp_guard: temp_guard,
    };
    let hello = HostFrame::PhoneHello {
        push,
        hello: build_phone_hello(&app, &client, &session),
        environment_id,
        label,
        phone_id: phone_hello_id_for_delivery(&client),
        trust_level: Some(trust_level),
        scopes: Some(scopes),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        tracing::error!(phone = %client.log_id(), "phone_hello failed to serialize; closing stream");
        close_socket_bounded(&mut socket).await;
        return;
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(limits::MESH_HELLO_WAIT_SECS);
    let sent = tokio::select! {
        res = tokio::time::timeout_at(deadline, socket.send(Message::Text(hello_text.into()))) => {
            matches!(res, Ok(Ok(())))
        }
        () = session.wait_closed() => false,
    };
    if !sent {
        close_socket_bounded(&mut socket).await;
        return;
    }
    let sender = session.sealed_sender();
    // This socket works, so older ones of the same phone have to show that they still do.
    let noise_pub = match client.as_ref() {
        PhoneDeliveryClient::Client(c) => &c.noise_pub,
        PhoneDeliveryClient::TemporaryWeb(t) => &t.noise_pub,
    };
    let listed = app.sockets.opened(client.log_id(), noise_pub);
    session.challenge = Some(listed.challenge());
    let host = app.host.clone();
    let connection = Box::pin(connection(
        socket,
        None,
        phone_app(
            app.host,
            app.options,
            app.inbox_wires,
            app.fleet_cache,
            app.cold_unread_warmed,
        ),
        Some(session),
        sender,
    ));
    let stalled = move |since| Duration::from_millis(host.stalled_ms_since(since));
    tokio::select! {
        biased; // what has arrived is read before the time is up
        () = connection => {}
        () = listed.abandoned(stalled) => {
            tracing::info!(phone = %client.log_id(), "an older phone stream was silent after a newer one opened: closing it");
        }
    }
}
