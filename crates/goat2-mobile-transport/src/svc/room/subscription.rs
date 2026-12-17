//! The account room subscription: the credential-safe WebSocket upgrade and the connect, replay, keepalive and
//! reconnect loop (Go `pen/mobile/account_room.go` `AccountRoomSub`).

use super::*;

type RoomSocket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

fn header_has_token(
    headers: &hyper::HeaderMap,
    name: hyper::header::HeaderName,
    token: &str,
) -> bool {
    headers.get_all(name).iter().any(|v| {
        v.to_str()
            .map(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
            .unwrap_or(false)
    })
}

/// Check a WebSocket upgrade answer: 101, `Upgrade: websocket`, `Connection: upgrade`, the expected
/// `Sec-WebSocket-Accept`, and no extension or subprotocol (none was offered).
pub(crate) fn check_upgrade_answer(
    status: u16,
    headers: &hyper::HeaderMap,
    key: &str,
) -> Result<(), RoomError> {
    if status != 101 {
        return Err(RoomError::Upgrade("status"));
    }
    if !header_has_token(headers, hyper::header::UPGRADE, "websocket") {
        return Err(RoomError::Upgrade("upgrade header"));
    }
    if !header_has_token(headers, hyper::header::CONNECTION, "upgrade") {
        return Err(RoomError::Upgrade("connection header"));
    }
    let accept = headers
        .get(hyper::header::SEC_WEBSOCKET_ACCEPT)
        .and_then(|v| v.to_str().ok())
        .ok_or(RoomError::Upgrade("accept"))?;
    if accept != derive_accept_key(key.as_bytes()) {
        return Err(RoomError::Upgrade("accept"));
    }
    if headers.contains_key(hyper::header::SEC_WEBSOCKET_EXTENSIONS)
        || headers.contains_key(hyper::header::SEC_WEBSOCKET_PROTOCOL)
    {
        return Err(RoomError::Upgrade("unrequested extension or protocol"));
    }
    Ok(())
}

fn room_ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(ACCOUNT_ROOM_READ_LIMIT);
    cfg.max_frame_size = Some(ACCOUNT_ROOM_READ_LIMIT);
    cfg
}

/// Open the room WebSocket at `url` (http(s) form, path included). The request is written by hyper, which logs
/// nothing; the bearer header is marked sensitive.
async fn open_room_socket(
    url: &Url,
    entitlement: Option<&Zeroizing<String>>,
    allow_loopback_http: bool,
) -> Result<RoomSocket, RoomError> {
    let stream = connect_origin(url, allow_loopback_http)
        .await
        .map_err(RoomError::Https)?;
    let (mut sender, conn) = hyper::client::conn::http1::Builder::new()
        .max_buf_size(16 << 10)
        .handshake::<_, Full<Bytes>>(TokioIo::new(stream))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let driver = tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    let key = generate_key();
    let mut builder = hyper::Request::builder()
        .method(hyper::Method::GET)
        .uri(request_target(url))
        .header(
            hyper::header::HOST,
            host_header(url).map_err(RoomError::Https)?,
        )
        .header(hyper::header::CONNECTION, "Upgrade")
        .header(hyper::header::UPGRADE, "websocket")
        .header(hyper::header::SEC_WEBSOCKET_VERSION, "13")
        .header(hyper::header::SEC_WEBSOCKET_KEY, key.as_str());
    if let Some(ent) = entitlement {
        let value = Zeroizing::new(format!("Bearer {}", ent.as_str()));
        let mut v = hyper::header::HeaderValue::from_str(&value)
            .map_err(|_| RoomError::OriginNotApproved)?;
        v.set_sensitive(true);
        builder = builder.header(hyper::header::AUTHORIZATION, v);
    }
    let req = builder
        .body(Full::new(Bytes::new()))
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let result = async {
        sender
            .ready()
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        check_upgrade_answer(resp.status().as_u16(), resp.headers(), &key)?;
        let upgraded = hyper::upgrade::on(resp)
            .await
            .map_err(|e| RoomError::Socket(e.to_string()))?;
        Ok(WebSocketStream::from_raw_socket(
            TokioIo::new(upgraded),
            Role::Client,
            Some(room_ws_config()),
        )
        .await)
    }
    .await;
    if result.is_err() {
        driver.abort();
    }
    result
}

// ---- The subscription ----

/// Receives a subscription's presence snapshots, state changes and non-fatal errors, in order, on one task.
/// A listener must return promptly. After [`AccountRoomSub::stop`] it receives only the final "stopped" state.
pub trait AccountRoomListener: Send + Sync + 'static {
    fn on_presence(&self, snapshot_json: String);
    fn on_state(&self, state: String);
    fn on_error(&self, message: String);
}

/// The room's deadlines (defaults: Go's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomTimings {
    /// Connect, upgrade, challenge, answer and the ready pong, together.
    pub auth_timeout: Duration,
    pub ping_every: Duration,
    pub pong_timeout: Duration,
    /// One publish write.
    pub publish_timeout: Duration,
    pub min_backoff: Duration,
    pub max_backoff: Duration,
    /// A connection that lasted longer resets the backoff.
    pub stable_after: Duration,
}

impl Default for RoomTimings {
    fn default() -> Self {
        Self {
            auth_timeout: Duration::from_secs(10),
            ping_every: Duration::from_secs(25),
            pong_timeout: Duration::from_secs(5),
            publish_timeout: Duration::from_secs(5),
            min_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(15),
            stable_after: Duration::from_secs(5),
        }
    }
}

/// The connectivity and lifecycle states (Go `UpdateNetworkState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkState {
    Wifi,
    Cellular,
    Offline,
    Background,
    Foreground,
}

impl NetworkState {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "wifi" => Self::Wifi,
            "cellular" => Self::Cellular,
            "offline" => Self::Offline,
            "background" => Self::Background,
            "foreground" => Self::Foreground,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Cellular => "cellular",
            Self::Offline => "offline",
            Self::Background => "background",
            Self::Foreground => "foreground",
        }
    }

    fn paused(self) -> bool {
        matches!(self, Self::Offline | Self::Background)
    }
}

enum RoomEvent {
    State(&'static str),
    Error(String),
    Presence(String),
}

struct Secrets {
    cipher: RoomCipher,
    tag: Zeroizing<[u8; 32]>,
    identity: PenIdentity,
    entitlement: Option<Zeroizing<String>>,
}

struct Outbound {
    frame: Vec<u8>,
    ack: oneshot::Sender<Result<(), RoomError>>,
}

struct State {
    stopped: bool,
    net: NetworkState,
    drop: Option<Arc<Notify>>,
    out: Option<mpsc::Sender<Outbound>>,
    presence: PresenceBook,
    secrets: Option<Secrets>,
}

struct Shared {
    account_id: String,
    url: Url,
    origin: String,
    allow_loopback_http: bool,
    timings: RoomTimings,
    state: Mutex<State>,
    wake: Notify,
    stop: watch::Sender<bool>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// An account room subscription (Go `AccountRoomSub`): it connects, keeps the room's presence, reconnects with
/// backoff, pauses while offline or in the background, and zeroizes every key it holds when stopped.
pub struct AccountRoomSub {
    shared: Arc<Shared>,
    callbacks: Mutex<Option<tokio::task::JoinHandle<()>>>,
    run: Mutex<Option<tokio::task::AbortHandle>>,
}

impl std::fmt::Debug for AccountRoomSub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountRoomSub")
            .field("account_id", &self.shared.account_id)
            .finish_non_exhaustive()
    }
}

impl AccountRoomSub {
    /// Subscribe to `account_id`'s room on `relay_url` with `room_key` (32 bytes) as `identity`, on `handle`'s
    /// runtime. A non-empty `entitlement` is sent as the bearer and requires `policy` to approve the relay.
    // discipline-allow: suppression-reason the subscription takes Go SubscribeAccountRoomWithEntitlement's arguments plus runtime, policy and timings
    #[allow(clippy::too_many_arguments)]
    pub fn subscribe(
        handle: &tokio::runtime::Handle,
        identity: &PenIdentity,
        account_id: &str,
        room_key: &[u8],
        relay_url: &str,
        entitlement: &str,
        listener: Arc<dyn AccountRoomListener>,
        policy: &RelayCredentialPolicy,
        timings: RoomTimings,
    ) -> Result<Self, RoomError> {
        let cipher = RoomCipher::new(account_id, room_key)?;
        let relay = relay_http_url(relay_url)?;
        websocket_url(relay.as_str(), &format!("/v1/account-room/{account_id}"))
            .map_err(|_| RoomError::InvalidRelayUrl)?;
        let origin = relay_origin(relay.as_str()).map_err(|_| RoomError::InvalidRelayUrl)?;
        let entitlement = match entitlement.trim() {
            "" => None,
            e => {
                if !policy.approves(&relay) {
                    return Err(RoomError::OriginNotApproved);
                }
                Some(Zeroizing::new(e.to_owned()))
            }
        };
        if relay.scheme() == "http" && !(policy.allow_loopback_http && is_loopback_host(&relay)) {
            return Err(RoomError::InvalidRelayUrl);
        }
        let mut url = relay.clone();
        url.set_path(&format!(
            "{}/v1/account-room/{account_id}",
            relay.path().trim_end_matches('/')
        ));
        let identity = PenIdentity::from_seeds(
            *Zeroizing::new(*identity.sign_seed()),
            *Zeroizing::new(*identity.noise_priv()),
        )
        .map_err(|_| RoomError::InvalidRoomKey)?;
        let (stop, stop_rx) = watch::channel(false);
        let shared = Arc::new(Shared {
            account_id: account_id.to_owned(),
            url,
            origin,
            allow_loopback_http: policy.allow_loopback_http,
            timings,
            state: Mutex::new(State {
                stopped: false,
                net: NetworkState::Foreground,
                drop: None,
                out: None,
                presence: PresenceBook::default(),
                secrets: Some(Secrets {
                    cipher,
                    tag: room_tag(account_id, room_key),
                    identity,
                    entitlement,
                }),
            }),
            wake: Notify::new(),
            stop,
        });
        let (events, rx) = mpsc::channel(64);
        let callbacks = handle.spawn(run_callbacks(Arc::clone(&shared), listener, rx));
        let run = handle.spawn(run(Arc::clone(&shared), events, stop_rx));
        Ok(Self {
            shared,
            callbacks: Mutex::new(Some(callbacks)),
            run: Mutex::new(Some(run.abort_handle())),
        })
    }

    /// The last network state applied.
    pub fn network_state(&self) -> NetworkState {
        self.shared.lock().net
    }

    /// Apply a connectivity or lifecycle change: offline and background drop the socket and pause; any other change
    /// of state drops a stale socket and reconnects at once.
    pub fn update_network_state(&self, state: &str) -> Result<(), RoomError> {
        let next =
            NetworkState::parse(state).ok_or(RoomError::Socket("unknown network state".into()))?;
        let drop = {
            let mut st = self.shared.lock();
            if st.stopped {
                return Err(RoomError::Stopped);
            }
            let prev = st.net;
            st.net = next;
            if next.paused() || prev != next {
                st.drop.clone()
            } else {
                None
            }
        };
        if let Some(d) = drop {
            d.notify_one();
        }
        self.shared.wake.notify_one();
        Ok(())
    }

    /// The latest presence snapshot JSON.
    pub fn snapshot_json(&self) -> String {
        self.shared
            .lock()
            .presence
            .snapshot_json(&self.shared.account_id)
    }

    /// Seal a presence delta for `node_id` and send it on the connected socket (bounded by the publish deadline).
    pub async fn publish_presence(
        &self,
        node_id: &str,
        name: &str,
        online: bool,
        relay: &str,
    ) -> Result<(), RoomError> {
        if !valid_node_id(node_id) {
            return Err(RoomError::InvalidNodeId);
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let plain = serde_json::to_vec(&PresenceOut {
            kind: "delta",
            nodes: vec![NodePresence {
                node_id: node_id.to_owned(),
                name: name.to_owned(),
                online,
                last_seen_ms: now_ms,
                relay: relay.to_owned(),
                meta_json: String::new(),
            }],
        })
        .map_err(|_| RoomError::MalformedPresence)?;
        if plain.len() > ACCOUNT_ROOM_MAX_PLAINTEXT {
            return Err(RoomError::PayloadTooLarge);
        }
        let (out, frame) = {
            let st = self.shared.lock();
            if st.stopped {
                return Err(RoomError::Stopped);
            }
            let out = st.out.clone().ok_or(RoomError::NotConnected)?;
            let secrets = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
            (out, secrets.cipher.seal(&plain)?)
        };
        if frame.len() > ACCOUNT_ROOM_MAX_MESSAGE {
            return Err(RoomError::PayloadTooLarge);
        }
        let (ack, done) = oneshot::channel();
        let send = async {
            out.send(Outbound { frame, ack })
                .await
                .map_err(|_| RoomError::NotConnected)?;
            done.await.unwrap_or(Err(RoomError::NotConnected))
        };
        tokio::time::timeout(self.shared.timings.publish_timeout, send)
            .await
            .unwrap_or(Err(RoomError::WriteTimeout))
    }

    /// Stop: close the socket, end the tasks and zeroize the room key, the presence key, the room tag, the signing
    /// key and the entitlement. Safe from any thread and from inside a listener call.
    pub fn stop(&self) {
        let drop = {
            let mut st = self.shared.lock();
            if st.stopped {
                return;
            }
            st.stopped = true;
            st.out = None;
            st.secrets = None;
            st.presence.clear();
            st.drop.take()
        };
        if let Some(d) = drop {
            d.notify_one();
        }
        let _ = self.shared.stop.send(true);
        self.shared.wake.notify_one();
        if let Some(run) = self.run.lock().unwrap_or_else(|e| e.into_inner()).take() {
            run.abort();
        }
    }

    /// Wait until the listener got its final "stopped" state (after [`AccountRoomSub::stop`]).
    pub async fn stopped(&self) {
        let h = self
            .callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(h) = h {
            let _ = h.await;
        }
    }
}

impl Drop for AccountRoomSub {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_callbacks(
    shared: Arc<Shared>,
    listener: Arc<dyn AccountRoomListener>,
    mut rx: mpsc::Receiver<RoomEvent>,
) {
    while let Some(ev) = rx.recv().await {
        if shared.lock().stopped {
            continue;
        }
        match ev {
            RoomEvent::State(s) => listener.on_state(s.to_owned()),
            RoomEvent::Error(e) => listener.on_error(e),
            RoomEvent::Presence(p) => listener.on_presence(p),
        }
    }
    listener.on_state("stopped".to_owned());
}

async fn emit(events: &mpsc::Sender<RoomEvent>, ev: RoomEvent) {
    let _ = events.send(ev).await;
}

async fn run(
    shared: Arc<Shared>,
    events: mpsc::Sender<RoomEvent>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let t = shared.timings;
    let mut backoff = t.min_backoff;
    loop {
        let (stopped, net) = {
            let st = shared.lock();
            (st.stopped, st.net)
        };
        if stopped {
            return;
        }
        if net.paused() {
            emit(&events, RoomEvent::State("paused")).await;
            tokio::select! {
                _ = stop_rx.wait_for(|s| *s) => return,
                () = shared.wake.notified() => {
                    backoff = t.min_backoff;
                    continue;
                }
            }
        }
        emit(&events, RoomEvent::State("connecting")).await;
        let started = tokio::time::Instant::now();
        let result = tokio::select! {
            r = run_once(&shared, &events) => r,
            _ = stop_rx.wait_for(|s| *s) => return,
        };
        {
            let st = shared.lock();
            if st.stopped {
                return;
            }
            if st.net.paused() {
                continue;
            }
        }
        emit(&events, RoomEvent::State("disconnected")).await;
        if let Err(e) = result {
            emit(&events, RoomEvent::Error(e.to_string())).await;
        }
        // A pending wake (a network change) reconnects at once.
        let woke = tokio::select! {
            biased;
            () = shared.wake.notified() => true,
            () = std::future::ready(()) => false,
        };
        if woke {
            backoff = t.min_backoff;
            continue;
        }
        if started.elapsed() > t.stable_after {
            backoff = t.min_backoff;
        }
        tokio::select! {
            _ = stop_rx.wait_for(|s| *s) => return,
            () = shared.wake.notified() => backoff = t.min_backoff,
            () = tokio::time::sleep(backoff) => backoff = (backoff * 2).min(t.max_backoff),
        }
    }
}

/// Clears the connection's registration when the connection ends.
struct ActiveGuard<'a> {
    shared: &'a Shared,
    drop: Arc<Notify>,
}

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.shared.lock();
        if st.drop.as_ref().is_some_and(|d| Arc::ptr_eq(d, &self.drop)) {
            st.drop = None;
            st.out = None;
        }
    }
}

async fn authenticate(shared: &Shared) -> Result<(RoomSocket, Vec<Vec<u8>>), RoomError> {
    let entitlement = {
        let st = shared.lock();
        let s = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
        s.entitlement.clone()
    };
    let mut ws = open_room_socket(
        &shared.url,
        entitlement.as_ref(),
        shared.allow_loopback_http,
    )
    .await?;
    let challenge = match ws.next().await {
        Some(Ok(Message::Binary(b))) if b.len() == 32 => b,
        Some(Ok(_)) => return Err(RoomError::MalformedChallenge),
        Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
        None => return Err(RoomError::Closed),
    };
    let answer = {
        let st = shared.lock();
        let s = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
        auth_answer(
            &s.identity,
            &shared.origin,
            &shared.account_id,
            &challenge,
            &s.tag,
        )
    };
    ws.send(Message::Binary(answer.into()))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    ws.send(Message::Text("ping".into()))
        .await
        .map_err(|e| RoomError::Socket(e.to_string()))?;
    let mut early: Vec<Vec<u8>> = Vec::new();
    let mut early_bytes = 0usize;
    loop {
        match ws.next().await {
            Some(Ok(Message::Text(t))) if t.as_str() == "pong" => break,
            Some(Ok(Message::Binary(b))) => {
                if early.len() >= ACCOUNT_ROOM_MAX_EARLY_FRAMES
                    || early_bytes + b.len() > ACCOUNT_ROOM_MAX_EARLY_BYTES
                {
                    return Err(RoomError::EarlyFramesExceeded);
                }
                early_bytes += b.len();
                early.push(b.to_vec());
            }
            Some(Ok(Message::Close(_))) | None => return Err(RoomError::Closed),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
        }
    }
    Ok((ws, early))
}

/// Decrypt and apply one presence frame (no listener call).
fn apply_frame(shared: &Shared, data: &[u8]) -> Result<bool, RoomError> {
    let mut st = shared.lock();
    if st.stopped {
        return Ok(false);
    }
    let plain = st
        .secrets
        .as_ref()
        .ok_or(RoomError::Stopped)?
        .cipher
        .open(data)?;
    st.presence.apply(&plain)?;
    Ok(true)
}

fn snapshot(shared: &Shared) -> Option<String> {
    let st = shared.lock();
    (!st.stopped).then(|| st.presence.snapshot_json(&shared.account_id))
}

async fn run_once(shared: &Shared, events: &mpsc::Sender<RoomEvent>) -> Result<(), RoomError> {
    let dropper = Arc::new(Notify::new());
    {
        let mut st = shared.lock();
        if st.stopped || st.net.paused() {
            return Ok(());
        }
        st.drop = Some(Arc::clone(&dropper));
        st.out = None;
    }
    let _guard = ActiveGuard {
        shared,
        drop: Arc::clone(&dropper),
    };
    let t = shared.timings;
    let (mut ws, early) = tokio::select! {
        r = tokio::time::timeout(t.auth_timeout, authenticate(shared)) => r.unwrap_or(Err(RoomError::AuthTimeout))?,
        () = dropper.notified() => return Err(RoomError::Dropped),
    };
    let (out_tx, mut out_rx) = mpsc::channel::<Outbound>(16);
    {
        let mut st = shared.lock();
        if st.stopped {
            return Ok(());
        }
        st.out = Some(out_tx);
    }
    emit(events, RoomEvent::State("connected")).await;
    let mut replayed = false;
    for frame in &early {
        match apply_frame(shared, frame) {
            Ok(applied) => replayed |= applied,
            Err(e) => emit(events, RoomEvent::Error(e.to_string())).await,
        }
    }
    // One snapshot for the whole replay (#6232), never one per cached frame.
    if replayed && let Some(s) = snapshot(shared) {
        emit(events, RoomEvent::Presence(s)).await;
    }
    drop(early);
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + t.ping_every, t.ping_every);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pong_deadline: Option<tokio::time::Instant> = None;
    loop {
        tokio::select! {
            () = dropper.notified() => return Err(RoomError::Dropped),
            Some(out) = out_rx.recv() => {
                let r = tokio::time::timeout(t.publish_timeout, ws.send(Message::Binary(out.frame.into())))
                    .await
                    .unwrap_or(Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed));
                let failed = r.is_err();
                let _ = out.ack.send(r.map_err(|_| RoomError::WriteTimeout));
                if failed {
                    return Err(RoomError::WriteTimeout);
                }
            }
            _ = ping.tick(), if pong_deadline.is_none() => {
                match tokio::time::timeout(t.pong_timeout, ws.send(Message::Text("ping".into()))).await {
                    Ok(Ok(())) => {}
                    _ => return Err(RoomError::WriteTimeout),
                }
                pong_deadline = Some(tokio::time::Instant::now() + t.pong_timeout);
            }
            () = tokio::time::sleep_until(pong_deadline.unwrap_or_else(tokio::time::Instant::now)), if pong_deadline.is_some() => {
                return Err(RoomError::PongTimeout);
            }
            msg = ws.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    if text.as_str() == "pong" {
                        pong_deadline = None;
                    }
                }
                Some(Ok(Message::Binary(data))) => match apply_frame(shared, &data) {
                    Ok(true) => {
                        if let Some(s) = snapshot(shared) {
                            emit(events, RoomEvent::Presence(s)).await;
                        }
                    }
                    Ok(false) => {}
                    Err(e) => emit(events, RoomEvent::Error(e.to_string())).await,
                },
                Some(Ok(Message::Close(_))) | None => return Err(RoomError::Closed),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(RoomError::Socket(e.to_string())),
            },
        }
    }
}
