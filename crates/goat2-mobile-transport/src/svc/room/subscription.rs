//! The account room subscription: the credential-safe WebSocket upgrade and the connect, replay, keepalive and
//! reconnect loop (Go `pen/mobile/account_room.go` `AccountRoomSub`).

use super::*;

type RoomIo = TokioIo<hyper::upgrade::Upgraded>;
type RoomSocket = WebSocketStream<RoomIo>;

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

/// Upgrade to the room WebSocket at `url` (http(s) form, path included) and return the raw upgraded stream. The
/// request is written by hyper, which logs nothing; the bearer header is marked sensitive.
async fn open_room_io(
    url: &Url,
    entitlement: Option<&Zeroizing<String>>,
    allow_loopback_http: bool,
) -> Result<RoomIo, RoomError> {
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
        Ok(TokioIo::new(upgraded))
    }
    .await;
    if result.is_err() {
        driver.abort();
    }
    result
}

/// Read the relay's challenge: exactly one final, unmasked binary frame of 32 bytes. It is read here, below
/// tungstenite, like the answer is written, so neither passes through its frame logging.
pub(crate) async fn read_challenge_frame<T: tokio::io::AsyncRead + Unpin>(
    io: &mut T,
) -> Result<[u8; 32], RoomError> {
    use tokio::io::AsyncReadExt;
    let mut head = [0u8; 2];
    io.read_exact(&mut head)
        .await
        .map_err(|_| RoomError::Closed)?;
    if head != [0x82, 32] {
        return Err(RoomError::MalformedChallenge);
    }
    let mut challenge = [0u8; 32];
    io.read_exact(&mut challenge)
        .await
        .map_err(|_| RoomError::Closed)?;
    Ok(challenge)
}

/// Write `payload` as one final, masked (client) binary frame (RFC 6455 5.2), outside tungstenite's frame logging.
pub(crate) async fn write_masked_binary<T: tokio::io::AsyncWrite + Unpin>(
    io: &mut T,
    payload: &[u8],
) -> Result<(), RoomError> {
    use tokio::io::AsyncWriteExt;
    let mut mask = [0u8; 4];
    getrandom::fill(&mut mask).map_err(|_| RoomError::Socket("no randomness".into()))?;
    let mut frame = Zeroizing::new(Vec::with_capacity(payload.len() + 14));
    frame.push(0x82);
    match payload.len() {
        n @ 0..=125 => frame.push(0x80 | n as u8),
        n @ 126..=0xFFFF => {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    io.write_all(&frame)
        .await
        .map_err(|e| RoomError::Socket(e.kind().to_string()))?;
    io.flush()
        .await
        .map_err(|e| RoomError::Socket(e.kind().to_string()))
}

/// Whether a queued publish may still be written: its caller still waits and its one deadline has not passed.
pub(crate) fn publish_still_wanted(
    deadline: tokio::time::Instant,
    caller_gone: bool,
    now: tokio::time::Instant,
) -> bool {
    !caller_gone && now < deadline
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
    /// The publish's one deadline (Go: one 5 s write deadline per publish).
    deadline: tokio::time::Instant,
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
    /// Held while a listener call runs: [`AccountRoomSub::stop`] waits on it, so no call is in flight when it returns.
    callback_gate: Mutex<()>,
    /// Set once the listener got its final "stopped".
    done: watch::Sender<bool>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn id(&self) -> usize {
        self as *const Shared as usize
    }
}

thread_local! {
    /// The subscription whose listener this thread is calling right now (0: none).
    static IN_CALLBACK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An account room subscription (Go `AccountRoomSub`): it connects, keeps the room's presence, reconnects with
/// backoff, pauses while offline or in the background, and zeroizes every key it holds when stopped.
pub struct AccountRoomSub {
    shared: Arc<Shared>,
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
            callback_gate: Mutex::new(()),
            done: watch::channel(false).0,
        });
        let (events, rx) = mpsc::channel(64);
        handle.spawn(run_callbacks(Arc::clone(&shared), listener, rx));
        let run = handle.spawn(run(Arc::clone(&shared), events, stop_rx));
        Ok(Self {
            shared,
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
        let deadline = tokio::time::Instant::now() + self.shared.timings.publish_timeout;
        let (ack, done) = oneshot::channel();
        let send = async {
            out.send(Outbound {
                frame,
                ack,
                deadline,
            })
            .await
            .map_err(|_| RoomError::NotConnected)?;
            done.await.unwrap_or(Err(RoomError::NotConnected))
        };
        tokio::time::timeout_at(deadline, send)
            .await
            .unwrap_or(Err(RoomError::WriteTimeout))
    }

    /// Stop: close the socket, end the tasks and zeroize the room key, the presence key, the room tag, the signing
    /// key and the entitlement. When it returns no listener call is running and none starts after it, except the
    /// final "stopped" (from inside a listener call it cannot wait for that very call; it returns at once). Safe from
    /// any thread; it may block briefly while a listener call finishes.
    pub fn stop(&self) {
        let drop = {
            let mut st = self.shared.lock();
            if st.stopped {
                None
            } else {
                st.stopped = true;
                st.out = None;
                st.secrets = None;
                st.presence.clear();
                Some(st.drop.take())
            }
        };
        if let Some(drop) = drop {
            if let Some(d) = drop {
                d.notify_one();
            }
            let _ = self.shared.stop.send(true);
            self.shared.wake.notify_one();
            if let Some(run) = self.run.lock().unwrap_or_else(|e| e.into_inner()).take() {
                run.abort();
            }
        }
        // Every stop, the first or a concurrent one, returns only after an in-flight listener call has finished.
        if IN_CALLBACK.with(|c| c.get()) != self.shared.id() {
            drop_guard(self.shared.callback_gate.lock());
        }
    }

    /// Wait until the listener got its final "stopped" state (after [`AccountRoomSub::stop`]); any number of callers
    /// may wait.
    pub async fn stopped(&self) {
        let mut rx = self.shared.done.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }
}

fn drop_guard<T>(g: std::sync::LockResult<std::sync::MutexGuard<'_, T>>) {
    drop(g.unwrap_or_else(|e| e.into_inner()));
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
        let _gate = shared
            .callback_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if shared.lock().stopped {
            continue;
        }
        let prev = IN_CALLBACK.with(|c| c.replace(shared.id()));
        match ev {
            RoomEvent::State(s) => listener.on_state(s.to_owned()),
            RoomEvent::Error(e) => listener.on_error(e),
            RoomEvent::Presence(p) => listener.on_presence(p),
        }
        IN_CALLBACK.with(|c| c.set(prev));
    }
    {
        let prev = IN_CALLBACK.with(|c| c.replace(shared.id()));
        listener.on_state("stopped".to_owned());
        IN_CALLBACK.with(|c| c.set(prev));
    }
    shared.done.send_replace(true);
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
    let mut io = open_room_io(
        &shared.url,
        entitlement.as_ref(),
        shared.allow_loopback_http,
    )
    .await?;
    drop(entitlement);
    let challenge = read_challenge_frame(&mut io).await?;
    let answer = Zeroizing::new({
        let st = shared.lock();
        let s = st.secrets.as_ref().ok_or(RoomError::Stopped)?;
        auth_answer(
            &s.identity,
            &shared.origin,
            &shared.account_id,
            &challenge,
            &s.tag,
        )
    });
    write_masked_binary(&mut io, &answer).await?;
    drop(answer);
    let mut ws = WebSocketStream::from_raw_socket(io, Role::Client, Some(room_ws_config())).await;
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
                // A publish whose caller gave up or whose deadline passed while it waited is dropped, never sent late.
                if !publish_still_wanted(out.deadline, out.ack.is_closed(), tokio::time::Instant::now()) {
                    continue;
                }
                let r = tokio::time::timeout_at(out.deadline, ws.send(Message::Binary(out.frame.into())))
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
