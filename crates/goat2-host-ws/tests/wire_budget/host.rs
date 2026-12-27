//! Ring B: the real WebSocket router (`goat2_host_ws::ws::router_with`) on loopback over a real
//! `LaneAStore`, behind a small `WsHost` that serves what a client subscribes to: settings,
//! providers, keybindings, projects, inbox, fleet, cards and thread lines from the store, live
//! thread events and terminals. Frames are read as the client reads them (payload text).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BotProfile, ThreadId};
use goat2_host_ports::api::{
    CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive, WsHost, command_error,
};
use goat2_host_store::{LaneAStore, ThreadStore};
use goat2_host_ws::ws::{WsOptions, router_with};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

pub const TOKEN: &str = "wire-budget-token";

pub type ProviderList = Option<Vec<goat2_contracts::ServerProviderEntry>>;

pub struct BudgetHost {
    pub store: Arc<LaneAStore>,
    pub cards: broadcast::Sender<CardUpdate>,
    pub live: broadcast::Sender<ThreadLive>,
    /// Stream ids the host still has live ([WsHost::live_streams]).
    pub live_streams: Mutex<HashSet<u64>>,
    /// Items still running ([WsHost::item_is_running]): the feed sends `item_started` only for those.
    pub running: Mutex<HashSet<String>>,
    pub settings: watch::Sender<goat2_contracts::HostSettings>,
    pub providers: watch::Sender<ProviderList>,
    pub keybindings: watch::Sender<Vec<goat2_contracts::KeybindingEntry>>,
    pub projects: watch::Sender<Vec<goat2_contracts::Project>>,
    pub inbox: watch::Sender<goat2_host_ports::core::inbox_feed::InboxState>,
    pub fleet: Mutex<Option<goat2_contracts::FleetSnapshot>>,
    pub host_status: watch::Sender<u64>,
    pub terminals: Option<Arc<goat2_host_ports::terminal::TerminalService>>,
    /// What [WsHost::settings_read_issue] answers (#5720).
    pub settings_read_issue: Mutex<Option<goat2_contracts::HostSettingsReadIssue>>,
}

impl BudgetHost {
    pub fn new(store: Arc<LaneAStore>) -> Self {
        Self {
            store,
            cards: broadcast::channel(4096).0,
            live: broadcast::channel(4096).0,
            live_streams: Mutex::default(),
            running: Mutex::default(),
            settings: watch::channel(goat2_contracts::HostSettings::default()).0,
            providers: watch::channel(None).0,
            keybindings: watch::channel(Vec::new()).0,
            projects: watch::channel(Vec::new()).0,
            inbox: watch::channel(Ok(Arc::default())).0,
            fleet: Mutex::new(None),
            host_status: watch::channel(0).0,
            terminals: None,
            settings_read_issue: Mutex::new(None),
        }
    }

    /// Appends `events` to `thread` and publishes the new card, as the host's card relay does.
    pub fn append_and_publish(
        &self,
        thread: &ThreadId,
        events: Vec<goat2_contracts::LogEvent>,
    ) -> goat2_host_store::Appended {
        let appended = self.store.append(thread, events).expect("append");
        let _ = self
            .cards
            .send(CardUpdate::Changed(Arc::new(appended.card.clone())));
        appended
    }
}

#[async_trait]
impl WsHost for BudgetHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn ui_token(&self) -> String {
        TOKEN.into()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.cards.subscribe()
    }
    fn watch_thread(&self, _: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        (self.live.subscribe(), Vec::new())
    }
    fn live_streams(&self, _: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        let live = self.live_streams.lock().unwrap();
        streams
            .iter()
            .copied()
            .filter(|s| live.contains(s))
            .collect()
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _: &ThreadId, item: &Arc<goat2_contracts::TurnItem>) -> bool {
        self.running.lock().unwrap().contains(item.id.as_str())
    }
    async fn command(&self, _: Command) -> CommandReply {
        Err(command_error(
            Reason::NotAvailable,
            "the wire-budget host runs no commands",
        ))
    }
    fn watch_settings(&self) -> watch::Receiver<goat2_contracts::HostSettings> {
        self.settings.subscribe()
    }
    fn settings_read_issue(&self) -> Option<goat2_contracts::HostSettingsReadIssue> {
        self.settings_read_issue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn watch_providers(&self) -> watch::Receiver<ProviderList> {
        self.providers.subscribe()
    }
    fn watch_keybindings(&self) -> Option<watch::Receiver<Vec<goat2_contracts::KeybindingEntry>>> {
        Some(self.keybindings.subscribe())
    }
    fn keybindings_config_path(&self) -> Option<String> {
        Some("/Users/me/.goat2/keybindings.json".into())
    }
    fn watch_projects(&self) -> Result<watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(self.projects.subscribe())
    }
    fn watch_inbox(
        &self,
    ) -> Option<watch::Receiver<goat2_host_ports::core::inbox_feed::InboxState>> {
        Some(self.inbox.subscribe())
    }
    fn fleet(&self) -> Option<Result<goat2_contracts::FleetSnapshot, String>> {
        self.fleet.lock().unwrap().clone().map(Ok)
    }
    fn watch_host_status(&self) -> watch::Receiver<u64> {
        self.host_status.subscribe()
    }
    fn terminals(&self) -> Option<Arc<goat2_host_ports::terminal::TerminalService>> {
        self.terminals.clone()
    }
}

/// A fresh store in its own temp dir (no fsync: the bytes are what matter here).
pub fn store() -> (tempfile::TempDir, Arc<LaneAStore>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(LaneAStore::open_unsynced(dir.path()).expect("open store").0);
    (dir, store)
}

/// The shipped options with the heartbeat moved out of the way (a ping in a measurement would be
/// noise; `idle-30s-thread-open` measures it on its own) and the env-driven switches pinned.
pub fn options() -> WsOptions {
    WsOptions {
        ping_interval: Duration::from_secs(24 * 3600),
        push: true,
        schema_binary: false,
        // The shipped default (on): a client gets client_ws.zstd/1 only when it negotiates it, and
        // these clients do not, so the rows measure JSON text frames.
        client_ws_zstd: true,
        ..WsOptions::default()
    }
}

/// Serves the router on loopback; the URL carries the UI token.
pub async fn serve(
    host: Arc<BudgetHost>,
    options: WsOptions,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = router_with(host, options);
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("ws://{addr}/ws?token={TOKEN}"), task)
}

pub struct Socket {
    inner: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    zstd: bool,
}

pub async fn connect(url: &str) -> Socket {
    let inner = tokio_tungstenite::connect_async(url)
        .await
        .expect("connect")
        .0;
    Socket { inner, zstd: false }
}

/// Connects and negotiates `client_ws.zstd/1` with the pinned 32 KiB dictionary (post-#5830), as a
/// browser on another device: this computer's own window gets no compression.
pub async fn connect_zstd(url: &str) -> Socket {
    use goat2_contracts::{
        CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_SHA256_16,
    };
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut request = url.into_client_request().expect("ws url");
    request
        .headers_mut()
        .insert("x-forwarded-for", "100.64.0.2".parse().expect("header"));
    let inner = tokio_tungstenite::connect_async(request)
        .await
        .expect("connect")
        .0;
    let mut ws = Socket { inner, zstd: false };
    send(
        &mut ws,
        json!({
            "type": "transport_negotiate",
            "reqId": "wire-zstd",
            "offer": [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
        }),
    )
    .await;
    let reply = until(&mut ws, |v| v["type"] == "transport_negotiated")
        .await
        .pop()
        .expect("transport_negotiated");
    let granted: Vec<&str> = reply.value["granted"]
        .as_array()
        .expect("granted array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        granted.contains(&CLIENT_WS_ZSTD_CAP) && granted.contains(&CLIENT_WS_ZSTD_DICT_CAP),
        "expected client_ws.zstd/1 + dict grant, got {}",
        reply.text
    );
    assert_eq!(
        reply.value["zstdDictHash"].as_str(),
        Some(CLIENT_WS_ZSTD_DICT_SHA256_16),
        "dict hash mismatch: {}",
        reply.text
    );
    assert!(reply.value.get("dictMismatch").is_none(), "{}", reply.text);
    assert!(reply.value.get("error").is_none(), "{}", reply.text);
    ws.zstd = true;
    ws
}

/// One frame as the client received it.
#[derive(Debug, Clone)]
pub struct Frame {
    pub text: String,
    pub value: Value,
    pub compressed_on_wire: bool,
}

/// Sends a client frame; answers its payload size.
pub async fn send(ws: &mut Socket, frame: Value) -> usize {
    let text = frame.to_string();
    let len = text.len();
    ws.inner
        .send(Message::Text(text.into()))
        .await
        .expect("send");
    len
}

/// The next host frame (text or decoded `client_ws.zstd/1` `Z1` binary), or None when the socket
/// ended. `timed`: give up after 60 s (a real clock); a paused clock reads without a deadline.
pub async fn next(ws: &mut Socket, timed: bool) -> Option<Frame> {
    use goat2_host_ws::ws::client_compression::{self, ClientWsZstdMode};
    loop {
        let message = if timed {
            tokio::time::timeout(Duration::from_secs(60), ws.inner.next())
                .await
                .expect("no frame from the host within 60 s")
        } else {
            ws.inner.next().await
        };
        match message? {
            Ok(Message::Text(text)) => {
                let text = text.to_string();
                if ws.zstd {
                    assert!(
                        client_compression::encode_outbound(&text, ClientWsZstdMode::Dict)
                            .is_none(),
                        "negotiated client_ws.zstd/1 socket received uncompressed compressible frame: {}",
                        text.get(..160).unwrap_or(&text)
                    );
                }
                let value = serde_json::from_str(&text).expect("host frame JSON");
                return Some(Frame {
                    text,
                    value,
                    compressed_on_wire: false,
                });
            }
            Ok(Message::Binary(packed)) => {
                assert!(ws.zstd, "binary frame on a JSON client socket");
                let text = client_compression::decode_binary_envelope(
                    &packed,
                    ClientWsZstdMode::Dict,
                    goat2_contracts::limits::HOST_FRAME_MAX_BYTES,
                )
                .expect("valid Z1 binary frame");
                let reencoded = client_compression::encode_outbound(&text, ClientWsZstdMode::Dict)
                    .expect("binary Z1 frame must be compressible");
                assert_eq!(
                    packed.len(),
                    reencoded.len(),
                    "live Z1 wire bytes must match client_compression::encode_outbound"
                );
                let value = serde_json::from_str(&text).expect("decoded host frame JSON");
                return Some(Frame {
                    text,
                    value,
                    compressed_on_wire: true,
                });
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Frames up to and including the first that `done` accepts (real clock).
pub async fn until(ws: &mut Socket, mut done: impl FnMut(&Value) -> bool) -> Vec<Frame> {
    let mut frames = Vec::new();
    loop {
        let frame = match tokio::time::timeout(Duration::from_secs(60), next(ws, false)).await {
            Ok(Some(frame)) => frame,
            outcome => {
                let last: Vec<&str> = frames
                    .iter()
                    .rev()
                    .take(3)
                    .map(|f: &Frame| f.text.get(..160).unwrap_or(&f.text))
                    .collect();
                panic!(
                    "{} before the expected frame; {} frames so far, the last: {last:#?}",
                    if outcome.is_err() {
                        "no frame for 60 s"
                    } else {
                        "the socket ended"
                    },
                    frames.len()
                );
            }
        };
        assert_ne!(
            frame.value["type"], "error",
            "host error frame: {}",
            frame.text
        );
        let stop = done(&frame.value);
        frames.push(frame);
        if stop {
            return frames;
        }
    }
}

/// A frame's text as it is counted. The store stamps lines with the wall clock (RFC 3339 with up to
/// nine fractional digits, trailing zeros trimmed) and folded digests carry wall-clock durations, so
/// the same frames differ by a few bytes (and compress differently) between runs. Counted here: each
/// fractional-second timestamp replaced by a synthetic one at its full width (nine digits, varied by
/// position so it compresses like real stamps), each random UUID (thread epochs) by the n-th of a
/// fixed series, a terminal cursor's numeric epoch at its width, each sealed blob's random name suffix
/// by a counter and each digest's `durationMs`
/// and `omittedBytes` at six fixed digits (or more when the value is longer), so a row is
/// the same on every run and never under the length that was sent. Integrity checks read the frames
/// as sent.
pub fn measured(text: &str) -> String {
    let b = text.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let mut out = String::with_capacity(text.len() + 64);
    let (mut i, mut stamps, mut blobs) = (0, 0u64, 0u32);
    let mut uuids: Vec<&str> = Vec::new();
    let hex = |i: usize| {
        b.get(i)
            .is_some_and(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    };
    while i < b.len() {
        let stamp = (0..19).all(|k| match k {
            4 | 7 => b.get(i + k) == Some(&b'-'),
            10 => b.get(i + k) == Some(&b'T'),
            13 | 16 => b.get(i + k) == Some(&b':'),
            _ => digit(i + k),
        }) && b.get(i + 19) == Some(&b'.');
        if stamp {
            let digits = b[i + 20..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            let k = stamps;
            stamps += 1;
            out.push_str(&format!(
                "2026-12-12T10:{:02}:{:02}.{:09}",
                (k / 60) % 60,
                k % 60,
                (k * 7_919_123) % 1_000_000_000
            ));
            i += 20 + digits;
            continue;
        }
        // A random UUID (a thread epoch, an id): the n-th distinct one in the text, at the same width.
        let uuid = (0..36).all(|k| {
            if [8, 13, 18, 23].contains(&k) {
                b.get(i + k) == Some(&b'-')
            } else {
                hex(i + k)
            }
        }) && (i == 0 || !hex(i - 1))
            && !hex(i + 36);
        if uuid {
            let found = &text[i..i + 36];
            let n = uuids.iter().position(|u| *u == found).unwrap_or_else(|| {
                uuids.push(found);
                uuids.len() - 1
            });
            out.push_str(&format!("00000000-0000-4000-8000-{n:012x}"));
            i += 36;
            continue;
        }
        // A sealed blob's file name ends in 8 random hex digits (`blobs/<item>-<hex8>.txt`).
        if text[i..].starts_with("blobs/") {
            let end = text[i..].find('"').map_or(text.len(), |p| i + p);
            let path = &text[i..end];
            match path
                .rfind('.')
                .and_then(|dot| dot.checked_sub(9).map(|dash| (dash, dot)))
            {
                Some((dash, dot))
                    if path.as_bytes()[dash] == b'-'
                        && path[dash + 1..dot].bytes().all(|c| c.is_ascii_hexdigit()) =>
                {
                    blobs += 1;
                    out.push_str(&format!("{}-{blobs:08x}{}", &path[..dash], &path[dot..]));
                }
                _ => out.push_str(path),
            }
            i = end;
            continue;
        }
        // A terminal cursor's time-based numeric epoch, at the same width.
        if text[i..].starts_with("\"epoch\":") && digit(i + 8) {
            let digits = b[i + 8..].iter().take_while(|c| c.is_ascii_digit()).count();
            out.push_str("\"epoch\":1");
            out.extend(std::iter::repeat_n('0', digits - 1));
            i += 8 + digits;
            continue;
        }
        // Wall-clock durations, and stored bytes that hold the stamps above.
        if let Some(key) = ["\"durationMs\":", "\"omittedBytes\":"]
            .into_iter()
            .find(|k| text[i..].starts_with(k))
        {
            let start = i + key.len();
            let digits = b[start..].iter().take_while(|c| c.is_ascii_digit()).count();
            out.push_str(key);
            // Six digits, or the value's own width when it is longer (never counted short).
            out.extend(std::iter::repeat_n('1', digits.saturating_sub(6)));
            out.push_str("104729");
            i = start + digits;
            continue;
        }
        let c = text[i..].chars().next().expect("char");
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// The counted texts of `frames` ([measured]).
pub fn texts(frames: &[Frame]) -> Vec<String> {
    frames.iter().map(|f| measured(&f.text)).collect()
}

pub fn bytes(frames: &[Frame]) -> usize {
    texts(frames).iter().map(String::len).sum()
}

/// Deterministic wire bytes of `frames`: compressed frames use `client_ws.zstd/1` (`Dict`) over the
/// normalized text ([measured]), uncompressed frames use their normalized text length.
pub fn wire_bytes(frames: &[Frame]) -> usize {
    use goat2_host_ws::ws::client_compression::{self, ClientWsZstdMode};
    frames
        .iter()
        .map(|f| {
            let norm = measured(&f.text);
            if f.compressed_on_wire {
                client_compression::encode_outbound(&norm, ClientWsZstdMode::Dict)
                    .map_or(norm.len(), |packed| packed.len())
            } else {
                norm.len()
            }
        })
        .sum()
}

/// Canonical JSON of a serializable value (the source side of a SHA-256 check).
pub fn canonical<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(&serde_json::to_value(value).expect("to value")).expect("to vec")
}

/// `subscribe_thread` (fresh unless `after` is a cursor), optionally folding settled turns.
pub fn subscribe_thread(thread: &str, fold: Option<bool>, after: Option<Value>) -> Value {
    let mut frame =
        json!({"type": "subscribe_thread", "subId": "thread", "threadId": thread, "after": after});
    if let Some(fold) = fold {
        frame["foldSettledTurns"] = json!(fold);
    }
    frame
}
