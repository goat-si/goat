//! Part 9 P9-1 on a real host connection: binary frames before a grant close with 1003, a
//! negotiated SchemaBinary frame goes down the normal frame path, a compression bomb closes the
//! connection, and terminal output rides S2 under the credit window while control frames do not wait.

use super::*;
use crate::api::{BotProfile, Command, CommandReply, Reason, StreamingItem, command_error};
use crate::store::LaneAStore;
use async_trait::async_trait;
use goat2_contracts::{EngineConfig, FollowUpMode, ThreadCreated, ThreadKind};
use goat2_mobile_transport::frame::{self as sb, Frame, StreamId};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct MinimalHost {
    store: Arc<LaneAStore>,
    cards: broadcast::Sender<CardUpdate>,
    lines: broadcast::Sender<ThreadLive>,
    terminals: Option<Arc<crate::terminal::TerminalService>>,
}

#[async_trait]
impl WsHost for MinimalHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }

    fn ui_token(&self) -> String {
        "secret".into()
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
        (self.lines.subscribe(), Vec::new())
    }
    fn live_streams(&self, _: &ThreadId, streams: &[u64]) -> std::collections::HashSet<u64> {
        streams.iter().copied().collect()
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _: &ThreadId, _: &Arc<goat2_contracts::TurnItem>) -> bool {
        false
    }
    fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
        self.terminals.clone()
    }
    async fn command(&self, _: Command) -> CommandReply {
        Err(command_error(
            Reason::InvalidRequest,
            "not served by this test host",
        ))
    }
}

fn created() -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        parent: None,
        launched_by: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

async fn serve(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
) -> (tempfile::TempDir, String) {
    serve_with(terminals, true).await
}

async fn serve_with(
    terminals: Option<Arc<crate::terminal::TerminalService>>,
    schema_binary: bool,
) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    store.create(&ThreadId::from("t"), created()).unwrap();
    let host = Arc::new(MinimalHost {
        store,
        cards: broadcast::channel(16).0,
        lines: broadcast::channel(16).0,
        terminals,
    });
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router_with(
        host,
        WsOptions {
            schema_binary,
            ..WsOptions::default()
        },
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (dir, format!("ws://{addr}/ws?token=secret"))
}

async fn connect(url: &str) -> Socket {
    tokio_tungstenite::connect_async(url).await.unwrap().0
}

/// As a browser on another device: a proxy on this computer passed the request on.
async fn connect_remote(url: &str) -> Socket {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", "100.64.0.2".parse().unwrap());
    tokio_tungstenite::connect_async(request).await.unwrap().0
}

async fn write(ws: &mut Socket, value: Value) {
    ws.send(ClientMessage::Text(value.to_string().into()))
        .await
        .unwrap();
}

async fn write_frame(ws: &mut Socket, frame: &Frame, compress: bool) {
    ws.send(ClientMessage::Binary(
        sb::encode(frame, compress).unwrap().into(),
    ))
    .await
    .unwrap();
}

/// The next message other than the host's heartbeat.
async fn next(ws: &mut Socket, wait: Duration) -> Option<ClientMessage> {
    loop {
        let msg = tokio::time::timeout(wait, ws.next()).await.ok()??.ok()?;
        if let ClientMessage::Text(text) = &msg {
            let value: Value = serde_json::from_str(text).unwrap();
            if test_ping::answered_ping(ws, &value).await {
                continue;
            }
        }
        return Some(msg);
    }
}

async fn text_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
    loop {
        match next(ws, Duration::from_secs(5))
            .await
            .expect("a frame within 5 s")
        {
            ClientMessage::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                if want(&value) {
                    return value;
                }
            }
            ClientMessage::Binary(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

async fn close_code(ws: &mut Socket) -> CloseCode {
    loop {
        match next(ws, Duration::from_secs(5))
            .await
            .expect("a close within 5 s")
        {
            ClientMessage::Close(Some(frame)) => return frame.code,
            ClientMessage::Close(None) => panic!("closed without a code"),
            _ => {}
        }
    }
}

async fn negotiate(ws: &mut Socket, offer: &[&str]) -> Value {
    write(
        ws,
        json!({"type": "transport_negotiate", "reqId": "n", "offer": offer}),
    )
    .await;
    text_until(ws, |f| f["type"] == "transport_negotiated").await
}

const FULL_OFFER: [&str; 4] = [
    "transport/quic-v1",
    "codec/schema-binary-v1",
    "flow/credit-window-v1",
    "codec/zstd-v1",
];

#[tokio::test]
async fn a_binary_frame_without_a_grant_closes_with_1003() {
    // The default host (switch off): an offer gets an empty grant and binary still closes.
    let (_off, off_url) = serve_with(None, WsOptions::default().schema_binary).await;
    let mut ws = connect(&off_url).await;
    let reply = negotiate(&mut ws, &FULL_OFFER).await;
    assert_eq!(reply["granted"], json!([]));
    write_frame(&mut ws, &Frame::data(StreamId::Control, 0, "{}"), false).await;
    assert_eq!(close_code(&mut ws).await, CloseCode::Unsupported);

    let (_dir, url) = serve(None).await;
    let mut ws = connect(&url).await;
    write_frame(&mut ws, &Frame::data(StreamId::Control, 0, "{}"), false).await;
    assert_eq!(close_code(&mut ws).await, CloseCode::Unsupported);

    // An offer without the credit window grants nothing: binary still closes.
    let mut ws = connect(&url).await;
    let reply = negotiate(&mut ws, &["codec/schema-binary-v1"]).await;
    assert_eq!(reply["granted"], json!([]));
    write_frame(&mut ws, &Frame::data(StreamId::Control, 0, "{}"), false).await;
    assert_eq!(close_code(&mut ws).await, CloseCode::Unsupported);
}

#[tokio::test]
async fn a_negotiated_frame_takes_the_text_path_and_a_bomb_closes() {
    let (_dir, url) = serve(None).await;
    let mut ws = connect(&url).await;
    let reply = negotiate(&mut ws, &FULL_OFFER).await;
    assert_eq!(reply["reqId"], "n");
    assert_eq!(
        reply["granted"],
        json!([
            "codec/schema-binary-v1",
            "flow/credit-window-v1",
            "codec/zstd-v1"
        ]),
        "no QUIC listener yet, so no transport/quic-v1"
    );
    // A compressed S0 frame reaches the frame parser like a text frame: an unknown type is a
    // bad_frame error that keeps its reqId.
    let big = format!(
        r#"{{"type":"no_such_frame","reqId":"r1","pad":"{}"}}"#,
        "z".repeat(4096)
    );
    write_frame(&mut ws, &Frame::data(StreamId::Control, 0, big), true).await;
    let err = text_until(&mut ws, |f| f["reqId"] == "r1").await;
    assert_eq!(err["code"], "bad_frame", "{err}");

    // 32 MiB of zeros declared as 4 KiB: decoding stops at the declared size and the connection closes.
    let bomb = zstd::bulk::compress(&vec![0u8; 32 * 1024 * 1024], 19).unwrap();
    let mut lying = sb::encode(&Frame::data(StreamId::Control, 1, "x".repeat(4096)), true).unwrap();
    lying.truncate(sb::HEADER_LEN);
    lying[16..20].copy_from_slice(&(bomb.len() as u32).to_be_bytes());
    lying.extend_from_slice(&bomb);
    ws.send(ClientMessage::Binary(lying.into())).await.unwrap();
    assert_eq!(close_code(&mut ws).await, CloseCode::Invalid);

    // A header declaring more than 8 MiB is refused before decoding.
    let mut ws = connect(&url).await;
    negotiate(&mut ws, &FULL_OFFER).await;
    let mut huge = sb::encode(&Frame::data(StreamId::Bulk, 0, "x".repeat(4096)), true).unwrap();
    huge[12..16].copy_from_slice(&(9u32 * 1024 * 1024).to_be_bytes());
    ws.send(ClientMessage::Binary(huge.into())).await.unwrap();
    assert_eq!(close_code(&mut ws).await, CloseCode::Size);
}

// The fake terminal core is a Unix socket server (goat2-host-terminal's fake_core is cfg(unix)).
#[cfg(unix)]
#[tokio::test]
async fn terminal_output_waits_for_s2_credit_while_control_frames_go_through() {
    use crate::terminal::fake_core::{FakeCore, record};
    use goat2_mobile_transport::flow::CREDIT_WINDOW_BYTES;
    use goat2_mobile_transport::frame::{DecodeLimits, FrameKind};
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    // The terminal service's data home is this test's own temporary folder, removed when it drops.
    let terminal_home = tempfile::tempdir().unwrap();
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: terminal_home.path().to_path_buf(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 4 << 20,
        },
    ));
    let (_dir, url) = serve(Some(terminals)).await;
    let mut ws = connect(&url).await;
    // No zstd: frame sizes on the wire then match the credit the host takes.
    negotiate(
        &mut ws,
        &["codec/schema-binary-v1", "flow/credit-window-v1"],
    )
    .await;
    write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = text_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "o1"
    })
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_string();
    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    // 12 inputs of 40 KB echo about 480 KB of output, nearly twice the window.
    for i in 0..12 {
        let data = format!("{i:02}{}\r", "q".repeat(40_000));
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":data}),
        )
        .await;
    }

    // Read without acknowledging until the host stops sending S2 frames.
    let mut in_flight = 0usize;
    let mut last_seq = None;
    let mut text_output = 0usize;
    while let Some(msg) = next(&mut ws, Duration::from_millis(800)).await {
        match msg {
            ClientMessage::Binary(bytes) => {
                let frame = sb::decode(&bytes, DecodeLimits::new(false)).unwrap();
                assert_eq!(frame.stream, StreamId::VtDelta);
                assert_eq!(
                    frame.seq,
                    last_seq.map_or(0, |s: u32| s + 1),
                    "S2 is in order"
                );
                let FrameKind::Data(text) = &frame.kind else {
                    panic!("data frame")
                };
                // The subscription's frames share S2 so they stay in order: its lifecycle
                // (`terminal_status`, `terminal_resume`) first, then output.
                let value: serde_json::Value = serde_json::from_str(text).unwrap();
                let expected = match frame.seq {
                    0 => "terminal_status",
                    1 => "terminal_resume",
                    _ => "terminal_output",
                };
                assert_eq!(value["type"], expected, "{}", &text[..text.len().min(80)]);
                in_flight += text.len();
                last_seq = Some(frame.seq);
            }
            ClientMessage::Text(text) if text.contains("terminal_output") => text_output += 1,
            _ => {}
        }
    }
    let last = last_seq.expect("terminal output arrived as S2 frames");
    assert!(
        in_flight <= CREDIT_WINDOW_BYTES && in_flight > CREDIT_WINDOW_BYTES / 2,
        "the host stopped at the window: {in_flight} bytes in flight"
    );
    assert_eq!(text_output, 0, "with a grant terminal output is binary");

    // S0: a command answer still arrives while S2 is blocked.
    write(
        &mut ws,
        json!({"type":"terminal_list","reqId":"l1","clientRequestId":"k2","threadId":"t"}),
    )
    .await;
    let listed = text_until(&mut ws, |f| f["reqId"] == "l1").await;
    assert_eq!(listed["ok"], true, "{listed}");

    // Acknowledging frees credit and the rest of the output follows.
    write_frame(&mut ws, &Frame::ack(StreamId::VtDelta, last), false).await;
    let more = next(&mut ws, Duration::from_secs(5))
        .await
        .expect("more output after the ack");
    let ClientMessage::Binary(bytes) = more else {
        panic!("expected S2, got {more:?}")
    };
    assert_eq!(
        sb::decode(&bytes, DecodeLimits::new(false)).unwrap().seq,
        last + 1
    );

    // An acknowledgement of a frame never sent is a protocol error.
    write_frame(&mut ws, &Frame::ack(StreamId::VtDelta, last + 1000), false).await;
    assert_eq!(close_code(&mut ws).await, CloseCode::Protocol);
}

#[tokio::test]
async fn client_ws_zstd_negotiates_compresses_bulk_and_bypasses_command_results() {
    use super::client_compression::{
        self, ClientWsZstdMode, HEADER_LEN, MAGIC, TAG_ZSTD_DICT, TAG_ZSTD_RAW,
    };
    use goat2_contracts::{CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP};

    // Default host options: schema_binary = false, client_ws_zstd = true.
    let (_dir, url) = serve_with(None, false).await;

    // 1. Dict match grants client_ws.zstd/1 + dict:<sha256-16> and compresses bulk thread replay frames.
    let mut ws = connect_remote(&url).await;
    let reply = negotiate(&mut ws, &[CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]).await;
    assert_eq!(
        reply["granted"],
        json!([CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP])
    );

    write(
        &mut ws,
        json!({"type": "subscribe_thread", "subId": "s1", "threadId": "t"}),
    )
    .await;
    let mut saw_compressed = false;
    let mut saw_caught_up = false;
    for _ in 0..10 {
        let msg = next(&mut ws, Duration::from_secs(5))
            .await
            .expect("frame during replay");
        let value: Value = match msg {
            ClientMessage::Binary(bytes) => {
                assert_eq!(&bytes[0..2], &MAGIC);
                assert_eq!(bytes[2], TAG_ZSTD_DICT);
                saw_compressed = true;
                let text = client_compression::decode_binary_envelope(
                    &bytes,
                    ClientWsZstdMode::Dict,
                    limits::HOST_FRAME_MAX_BYTES,
                )
                .expect("decode host Z1 binary frame");
                serde_json::from_str(&text).unwrap()
            }
            ClientMessage::Text(text) => serde_json::from_str(&text).unwrap(),
            other => panic!("unexpected {other:?}"),
        };
        if value["type"] == "thread_caught_up" {
            saw_caught_up = true;
            break;
        }
    }
    assert!(saw_caught_up, "thread_caught_up received");
    assert!(
        saw_compressed,
        "at least one bulk replay frame arrived compressed under client_ws.zstd/1"
    );

    // 2. Mandatory secret-frame bypass on the live negotiated connection:
    // a command_result (even for a large payload) ALWAYS arrives as plain Message::Text, never binary.
    write(
        &mut ws,
        json!({
            "type": "list_secrets",
            "reqId": "sec_req_1",
            "clientRequestId": "c_sec_1"
        }),
    )
    .await;
    let mut got_secret_reply_as_text = false;
    for _ in 0..5 {
        match next(&mut ws, Duration::from_secs(5))
            .await
            .expect("command_result frame")
        {
            ClientMessage::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["reqId"] == "sec_req_1" {
                    got_secret_reply_as_text = true;
                    break;
                }
            }
            ClientMessage::Binary(bytes) => {
                let text = client_compression::decode_binary_envelope(
                    &bytes,
                    ClientWsZstdMode::Dict,
                    limits::HOST_FRAME_MAX_BYTES,
                )
                .unwrap();
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_ne!(
                    value["type"], "command_result",
                    "command_result must NEVER be compressed into a binary frame"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert!(got_secret_reply_as_text);

    // 3. Zip-bomb over Z1 closes with 1009 (declared > 8 MiB) and 1007 (lying length).
    let bomb = zstd::bulk::compress(&vec![b'a'; 16 * 1024 * 1024], 3).unwrap();
    let mut huge = Vec::with_capacity(HEADER_LEN + bomb.len());
    huge.extend_from_slice(&MAGIC);
    huge.push(TAG_ZSTD_RAW);
    huge.push(0);
    huge.extend_from_slice(&(16u32 * 1024 * 1024).to_be_bytes());
    huge.extend_from_slice(&bomb);
    ws.send(ClientMessage::Binary(huge.into())).await.unwrap();
    assert_eq!(close_code(&mut ws).await, CloseCode::Size);

    // 4. Dictionary hash mismatch falls back cleanly to identity UTF-8 JSON (0 binary frames).
    let mut mismatch_ws = connect_remote(&url).await;
    let reply = negotiate(
        &mut mismatch_ws,
        &[CLIENT_WS_ZSTD_CAP, "dict:0000000000000000"],
    )
    .await;
    assert_eq!(reply["granted"], json!([]));
    assert_eq!(reply["dictMismatch"], json!(true));
    write(
        &mut mismatch_ws,
        json!({"type": "subscribe_thread", "subId": "s2", "threadId": "t"}),
    )
    .await;
    for _ in 0..10 {
        match next(&mut mismatch_ws, Duration::from_secs(5))
            .await
            .expect("identity frame")
        {
            ClientMessage::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "thread_caught_up" {
                    break;
                }
            }
            ClientMessage::Binary(_) => {
                panic!("mismatched dictionary must fall back to plain text JSON, never binary")
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    // Sending a Z1 frame after mismatch (unnegotiated) closes with 1003.
    mismatch_ws
        .send(ClientMessage::Binary(
            vec![b'Z', b'1', 0, 0, 0, 0, 0, 0].into(),
        ))
        .await
        .unwrap();
    assert_eq!(close_code(&mut mismatch_ws).await, CloseCode::Unsupported);
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_ws_binary_streams_t1_frames_and_rejects_inbound_t1() {
    use crate::terminal::ws::binary::{
        TERMINAL_WS_BINARY_CAP, decode_terminal_output, encode_terminal_output,
    };

    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let service = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/tmp/goat2-t1-test".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        },
    ));
    let info = service.open("t", "/work", vec![], 80, 24).await.unwrap();
    let (_dir, url) = serve_with(Some(service), false).await;

    // 1. Negotiate terminal_ws.binary/1 and subscribe to the terminal.
    let mut ws = connect(&url).await;
    let reply = negotiate(&mut ws, &[TERMINAL_WS_BINARY_CAP]).await;
    assert_eq!(reply["granted"], json!([TERMINAL_WS_BINARY_CAP]));

    write(
        &mut ws,
        json!({
            "type": "subscribe_terminal",
            "subId": "sub-t1",
            "terminalId": info.address,
            "cols": 80,
            "rows": 24,
        }),
    )
    .await;

    // Wait for initial PAINT binary T1 frame.
    loop {
        match next(&mut ws, Duration::from_secs(5))
            .await
            .expect("terminal frame")
        {
            ClientMessage::Binary(bytes) => {
                let decoded = decode_terminal_output(&bytes).expect("valid T1");
                assert_eq!(decoded.sub_id, "sub-t1");
                assert_eq!(decoded.terminal_id, info.address);
                if String::from_utf8_lossy(&decoded.data).contains("PAINT") {
                    break;
                }
            }
            ClientMessage::Text(text) => {
                let value: Value = serde_json::from_str(&text).unwrap();
                assert_ne!(
                    value["type"], "terminal_output",
                    "negotiated binary stream must send terminal_output as T1 binary, not JSON"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    // 2. Emit split multi-byte UTF-8 (Korean + emoji) across PTY chunks.
    let payload = "한글🚀완료".as_bytes();
    core.emit(&info.address, &payload[..2]);
    core.emit(&info.address, &payload[2..8]);
    core.emit(&info.address, &payload[8..]);

    let mut received = Vec::new();
    while received.len() < payload.len() {
        if let ClientMessage::Binary(bytes) = next(&mut ws, Duration::from_secs(5))
            .await
            .expect("T1 utf8 frame")
        {
            let decoded = decode_terminal_output(&bytes).expect("valid T1");
            assert!(std::str::from_utf8(&decoded.data).is_ok());
            received.extend_from_slice(&decoded.data);
        }
    }
    assert_eq!(received, payload);

    // 3. Inbound client T1 frame is rejected fail-closed with 1002 (host-to-client only).
    let client_t1 = encode_terminal_output("sub-t1", &info.address, 1, 1, None, false, false, b"x")
        .expect("t1 frame");
    ws.send(ClientMessage::Binary(client_t1.into()))
        .await
        .unwrap();
    assert_eq!(close_code(&mut ws).await, CloseCode::Protocol);

    // 4. SchemaBinary grant suppresses terminal_ws.binary/1 so S2 credit framing stays unambiguous.
    let (_dir2, sb_url) = serve_with(None, true).await;
    let mut sb_ws = connect(&sb_url).await;
    let sb_reply = negotiate(
        &mut sb_ws,
        &[
            "codec/schema-binary-v1",
            "flow/credit-window-v1",
            TERMINAL_WS_BINARY_CAP,
        ],
    )
    .await;
    assert_eq!(
        sb_reply["granted"],
        json!(["codec/schema-binary-v1", "flow/credit-window-v1"])
    );
}

/// `client_ping` is answered with its own id and clock, and with `terminal_seq/1` every output of an attach
/// comes before its `terminal_exited` and below `finalSeq`. A client that did not offer it sees neither field.
#[cfg(unix)]
#[tokio::test]
async fn pings_are_answered_and_the_last_output_comes_before_the_numbered_end() {
    use crate::terminal::ws::binary::{TERMINAL_WS_BINARY_CAP, decode_terminal_output};
    use goat2_contracts::{CLIENT_PING_CAP, TERMINAL_SEQ_CAP};

    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let terminal_home = tempfile::tempdir().unwrap();
    let service = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: terminal_home.path().to_path_buf(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        },
    ));
    let offers: [&[&str]; 3] = [
        &[TERMINAL_WS_BINARY_CAP],
        &[CLIENT_PING_CAP, TERMINAL_SEQ_CAP],
        &[TERMINAL_WS_BINARY_CAP, CLIENT_PING_CAP, TERMINAL_SEQ_CAP],
    ];
    let (_dir, url) = serve_with(Some(service.clone()), false).await;
    for offer in offers {
        let numbered = offer.contains(&TERMINAL_SEQ_CAP);
        let info = service.open("t", "/work", vec![], 80, 24).await.unwrap();
        let mut ws = connect(&url).await;
        assert_eq!(negotiate(&mut ws, offer).await["granted"], json!(offer));
        if numbered {
            write(
                &mut ws,
                json!({"type": "client_ping", "id": 7, "clientTsMs": 1_234}),
            )
            .await;
            let pong = text_until(&mut ws, |f| f["type"] == "client_pong").await;
            assert_eq!(
                (&pong["id"], &pong["clientTsMs"]),
                (&json!(7), &json!(1_234))
            );
            assert!(pong["hostTsMs"].as_u64().unwrap() > 1_600_000_000_000);
        }
        write(
            &mut ws,
            json!({"type": "subscribe_terminal", "subId": "s", "terminalId": info.address, "cols": 80, "rows": 24}),
        )
        .await;

        let (mut output, mut seqs, mut finished) = (String::new(), Vec::new(), false);
        let end = loop {
            match next(&mut ws, Duration::from_secs(5))
                .await
                .expect("a terminal frame")
            {
                ClientMessage::Binary(bytes) => {
                    let frame = decode_terminal_output(&bytes).unwrap();
                    output.push_str(&String::from_utf8_lossy(&frame.data));
                    seqs.push(frame.seq);
                }
                ClientMessage::Text(text) => {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    match value["type"].as_str() {
                        Some("terminal_output") => {
                            output.push_str(value["data"].as_str().unwrap());
                            seqs.push(value.get("seq").map(|seq| seq.as_u64().unwrap()));
                        }
                        Some("terminal_exited") => break value,
                        _ => {}
                    }
                }
                other => panic!("unexpected {other:?}"),
            }
            if !finished && output.contains("PAINT") {
                finished = true;
                for part in ["one ", "two ", "last words"] {
                    core.emit(&info.address, part.as_bytes());
                }
                core.finish(&info.address, "exited", Some(0));
                core.close_streams(&info.address, json!({"reason": "exited", "exit_code": 0}));
            }
        };
        assert!(output.ends_with("one two last words"), "{output:?}");
        if numbered {
            let seqs: Vec<u64> = seqs.into_iter().map(|seq| seq.expect("numbered")).collect();
            assert!(seqs.is_sorted(), "{seqs:?}");
            assert!(*seqs.last().unwrap() < end["finalSeq"].as_u64().unwrap());
        } else {
            assert!(seqs.iter().all(Option::is_none));
            assert!(end.get("finalSeq").is_none());
        }
    }
}

#[tokio::test]
async fn only_a_remote_client_gets_compressed_frames() {
    use crate::terminal::ws::binary::TERMINAL_WS_BINARY_CAP;
    use goat2_contracts::{CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP};
    let (_dir, url) = serve_with(None, false).await;
    let offer = [
        CLIENT_WS_ZSTD_CAP,
        CLIENT_WS_ZSTD_DICT_CAP,
        TERMINAL_WS_BINARY_CAP,
    ];
    let local = negotiate(&mut connect(&url).await, &offer).await;
    assert_eq!(local["granted"], json!([TERMINAL_WS_BINARY_CAP]));
    let remote = negotiate(&mut connect_remote(&url).await, &offer).await;
    assert_eq!(remote["granted"], json!(offer));
}
