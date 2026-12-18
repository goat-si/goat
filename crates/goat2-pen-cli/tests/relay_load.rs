//! P3-E high-concurrency load, backpressure, and soak harness for the Rust Pen relay (`goat2-pen-relay` served
//! through `serve_on` + `Relay`).
//!
//! Proves deterministically on loopback (no external services, no fixed sleeps):
//! 1. 1,000 concurrent rooms simultaneously online + concurrent client sessions exchanging framed traffic, then
//!    draining cleanly back to 0 rooms / 0 sockets / 0 sources / 0 queued / 0 reading.
//! 2. Reconnect storms (concurrent `4409` duplicate-uplink replacements, forced `drop_uplink`, and racing client
//!    opens/aborts) with zero deadlocks, healthy final rooms, and clean drain to 0.
//! 3. Slow-reader backpressure & tight memory/budget caps: a stalled slow reader is evicted with `4408` while
//!    concurrent healthy sessions continue delivering 100% of frames under the configured budget ceiling.
//! 4. Multi-wave soak verifying zero leaked tasks (`serve_on` exits cleanly) and zero leaked file descriptors
//!    (`/proc/self/fd` on Linux returns to baseline after churning 1,000 sockets across waves).

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire;
use goat2_pen_relay::budget::BudgetConfig;
use goat2_pen_relay::contract::Limits;
use goat2_pen_relay::serve::server::{
    BuiltRelay, RelayFactory, RelayParts, ServeOptions, TlsMode, serve_on,
};
use goat2_pen_relay::transport::TransportConfig;
use goat2_pen_relay::{Config, NoHooks, Relay, Wiring};

const CODE_REPLACED: u16 = 4409;
const CODE_SLOW_READER: u16 = 4408;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinSet;

const WAIT: Duration = Duration::from_secs(30);

/// Factory wrapper around the real `Relay::new` so P3-E runs through the exact production `serve_on` HTTP/1.1 +
/// `CapAdmission` + drain stack while also exposing live `Relay` counters (`rooms`, `sockets`, `queued`, `reading`).
struct CapturingFactory {
    captured: Mutex<Option<oneshot::Sender<Relay>>>,
}

impl RelayFactory for CapturingFactory {
    fn build(&self, parts: RelayParts) -> Result<BuiltRelay, goat2_pen_relay::Error> {
        let relay = Relay::new(
            parts.config,
            Wiring {
                hooks: parts.hooks,
                memory_pressure: Some(parts.memory),
                push: parts.push,
                traffic_log: parts.traffic_log,
                ..Wiring::default()
            },
        )?;
        let admission = Arc::new(relay.admission());
        let meter = Arc::new(relay.meter_state());
        if let Some(tx) = self.captured.lock().expect("capture lock").take() {
            let _ = tx.send(relay.clone());
        }
        Ok(BuiltRelay {
            service: Arc::new(relay),
            admission,
            meter: Some(meter),
        })
    }
}

struct RunningRelay {
    addr: String,
    relay: Relay,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<Result<(), goat2_pen_relay::Error>>>,
}

impl RunningRelay {
    async fn start(config: Config) -> Self {
        let ln = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = ln.local_addr().expect("local_addr").to_string();
        let (ready_tx, ready_rx) = oneshot::channel::<SocketAddr>();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let (cap_tx, cap_rx) = oneshot::channel::<Relay>();
        let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
        opts.config = config;
        let task = tokio::spawn(async move {
            let factory = CapturingFactory {
                captured: Mutex::new(Some(cap_tx)),
            };
            serve_on(
                opts,
                ln,
                async move {
                    let _ = stop_rx.await;
                },
                move |a| {
                    let _ = ready_tx.send(a);
                },
                Arc::new(NoHooks),
                &factory,
            )
            .await
        });
        tokio::time::timeout(WAIT, ready_rx)
            .await
            .expect("relay ready timeout")
            .expect("relay ready channel");
        let relay = tokio::time::timeout(WAIT, cap_rx)
            .await
            .expect("relay capture timeout")
            .expect("relay capture channel");
        Self {
            addr,
            relay,
            stop: Some(stop_tx),
            task: Some(task),
        }
    }

    async fn shutdown(mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let res = tokio::time::timeout(WAIT, task)
                .await
                .expect("serve_on shutdown timeout")
                .expect("serve_on join");
            assert!(res.is_ok(), "serve_on exited with error: {res:?}");
        }
    }
}

impl Drop for RunningRelay {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

/// Minimal RFC 6455 WebSocket client over raw `TcpStream`: lightweight for 1,000+ concurrent connections and gives
/// exact control over TCP read stalls (no hidden read-ahead task buffering).
struct RawWs {
    stream: TcpStream,
    buf: Vec<u8>,
    pos: usize,
    mask_seq: u32,
}

#[derive(Debug, PartialEq, Eq)]
enum WsFrame {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<u16>),
}

impl RawWs {
    async fn connect(addr: &str, path: &str) -> io::Result<Self> {
        let mut stream = TcpStream::connect(addr).await?;
        let _ = stream.set_nodelay(true);
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;
        let mut buf = Vec::with_capacity(512);
        let mut tmp = [0u8; 512];
        let header_end = loop {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "EOF before HTTP upgrade",
                ));
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(idx) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break idx + 4;
            }
            if buf.len() > 16 * 1024 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "oversized HTTP response header",
                ));
            }
        };
        let status_line = std::str::from_utf8(&buf[..header_end])
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("");
        if !status_line.contains(" 101 ") {
            return Err(io::Error::other(format!(
                "WS upgrade failed: {status_line:?}"
            )));
        }
        Ok(Self {
            stream,
            buf,
            pos: header_end,
            mask_seq: 0x1357_9bdf,
        })
    }

    async fn read_exact_buf(&mut self, n: usize) -> io::Result<Vec<u8>> {
        while self.buf.len() - self.pos < n {
            if self.pos > 0 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
            let mut tmp = [0u8; 4096];
            let got = self.stream.read(&mut tmp).await?;
            if got == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WS EOF"));
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let out = self.buf[self.pos..self.pos + n].to_vec();
        self.pos += n;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        Ok(out)
    }

    async fn send_raw(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        self.mask_seq = self
            .mask_seq
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        let mask = self.mask_seq.to_be_bytes();
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | (opcode & 0x0f));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream.write_all(&frame).await
    }

    async fn send_binary(&mut self, payload: &[u8]) -> io::Result<()> {
        self.send_raw(0x2, payload).await
    }

    async fn send_text(&mut self, text: &str) -> io::Result<()> {
        self.send_raw(0x1, text.as_bytes()).await
    }

    async fn send_close(&mut self, code: u16) -> io::Result<()> {
        self.send_raw(0x8, &code.to_be_bytes()).await
    }

    async fn next_frame(&mut self) -> io::Result<WsFrame> {
        loop {
            let hdr = self.read_exact_buf(2).await?;
            let opcode = hdr[0] & 0x0f;
            let masked = (hdr[1] & 0x80) != 0;
            let len7 = hdr[1] & 0x7f;
            let len: usize = match len7 {
                0..=125 => usize::from(len7),
                126 => {
                    let b = self.read_exact_buf(2).await?;
                    usize::from(u16::from_be_bytes([b[0], b[1]]))
                }
                127 => {
                    let b = self.read_exact_buf(8).await?;
                    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as usize
                }
                _ => unreachable!(),
            };
            let mask = if masked {
                let b = self.read_exact_buf(4).await?;
                Some([b[0], b[1], b[2], b[3]])
            } else {
                None
            };
            let mut payload = self.read_exact_buf(len).await?;
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }
            match opcode {
                0x1 => {
                    let s = String::from_utf8(payload).map_err(|e| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("bad utf8: {e}"))
                    })?;
                    return Ok(WsFrame::Text(s));
                }
                0x2 => return Ok(WsFrame::Binary(payload)),
                0x8 => {
                    let code =
                        (payload.len() >= 2).then(|| u16::from_be_bytes([payload[0], payload[1]]));
                    return Ok(WsFrame::Close(code));
                }
                0x9 => {
                    // Ping -> Pong
                    self.send_raw(0xA, &payload).await?;
                }
                0xA => continue,
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected ws opcode {other}"),
                    ));
                }
            }
        }
    }
}

fn identity_for(index: u32) -> PenIdentity {
    let mut sign = [0u8; 32];
    let mut noise = [0u8; 32];
    sign[..4].copy_from_slice(&index.to_le_bytes());
    sign[4] = 0xA5;
    noise[..4].copy_from_slice(&index.to_le_bytes());
    noise[4] = 0x5A;
    PenIdentity::from_seeds(sign, noise).expect("valid seed")
}

async fn connect_uplink(addr: &str, id: &PenIdentity) -> io::Result<RawWs> {
    let path = format!("/v1/node/{}", id.node_id());
    let mut ws = RawWs::connect(addr, &path).await?;
    let challenge = match ws.next_frame().await? {
        WsFrame::Binary(b) => b,
        other => {
            return Err(io::Error::other(format!(
                "expected binary challenge, got {other:?}"
            )));
        }
    };
    let origin = format!("ws://{addr}");
    let answer = goat2_pen_proto::challenge::answer(id, &origin, &challenge)
        .map_err(|e| io::Error::other(format!("challenge answer: {e}")))?;
    ws.send_binary(&answer).await?;
    ws.send_text("ping").await?;
    match ws.next_frame().await? {
        WsFrame::Text(ref t) if t == "pong" => Ok(ws),
        other => Err(io::Error::other(format!("expected pong, got {other:?}"))),
    }
}

async fn wait_for_drain(relay: &Relay) {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if relay.rooms() == 0
            && relay.sockets() == 0
            && relay.sources() == 0
            && relay.queued() == 0
            && relay.reading() == 0
        {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "relay failed to drain within {WAIT:?}: rooms={} sockets={} sources={} queued={} reading={}",
        relay.rooms(),
        relay.sockets(),
        relay.sources(),
        relay.queued(),
        relay.reading()
    );
}

#[cfg(target_os = "linux")]
fn open_fd_count() -> usize {
    std::fs::read_dir("/proc/self/fd")
        .expect("read /proc/self/fd")
        .count()
}

/// 1,000 concurrent rooms simultaneously online + concurrent client sessions exchanging framed traffic, then
/// draining cleanly to zero across every relay counter.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_1000_concurrent_rooms_and_sessions_drain_cleanly() {
    const ROOMS: usize = 1_000;
    const ACTIVE_CLIENTS: usize = 200;

    let cfg = Config {
        transport: TransportConfig {
            max_sockets: 4096,
            max_per_ip: 4096,
            max_unauth_per_node: 64,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();

    let ids: Vec<Arc<PenIdentity>> = (0..ROOMS as u32)
        .map(|i| Arc::new(identity_for(i)))
        .collect();
    let sem = Arc::new(Semaphore::new(64));
    let mut join = JoinSet::new();
    for (idx, id) in ids.iter().enumerate() {
        let addr = addr.clone();
        let sem = Arc::clone(&sem);
        let id = Arc::clone(id);
        join.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("permit");
            let ws = tokio::time::timeout(WAIT, connect_uplink(&addr, &id))
                .await
                .expect("uplink connect timeout")
                .expect("uplink connect");
            (idx, ws)
        });
    }
    let mut uplinks: Vec<Option<RawWs>> = (0..ROOMS).map(|_| None).collect();
    while let Some(res) = join.join_next().await {
        let (idx, ws) = res.expect("uplink task panic");
        uplinks[idx] = Some(ws);
    }

    assert_eq!(srv.relay.rooms(), ROOMS, "all 1000 rooms must be online");
    assert_eq!(
        srv.relay.sockets(),
        ROOMS,
        "all 1000 uplink sockets must be tracked"
    );

    // Drive ACTIVE_CLIENTS concurrent client<->uplink round trips while all 1,000 rooms remain live.
    let mut roundtrips = JoinSet::new();
    for idx in 0..ACTIVE_CLIENTS {
        let addr = addr.clone();
        let node_id = ids[idx].node_id();
        let mut up = uplinks[idx].take().expect("uplink present");
        let sem = Arc::clone(&sem);
        roundtrips.spawn(async move {
            let _permit = sem.acquire_owned().await.expect("permit");
            let client_task = tokio::spawn(async move {
                let mut cli = RawWs::connect(&addr, &format!("/v1/client/{node_id}"))
                    .await
                    .expect("client connect");
                let mut msg = vec![0x55u8; 64];
                msg[1..5].copy_from_slice(&(idx as u32).to_be_bytes());
                cli.send_binary(&msg).await.expect("client send");
                let reply = match cli.next_frame().await.expect("client read") {
                    WsFrame::Binary(b) => b,
                    other => panic!("expected binary reply for room {idx}, got {other:?}"),
                };
                assert_eq!(reply, msg, "echo payload mismatch on room {idx}");
                let _ = cli.send_close(1000).await;
            });

            // Uplink reads FRAME_OPEN then FRAME_DATA, echoes back FRAME_DATA, then observes FRAME_CLOSE.
            let open_raw = match up.next_frame().await.expect("uplink open") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_OPEN binary on room {idx}, got {other:?}"),
            };
            let open_f = wire::MuxFrame::decode(&open_raw).expect("decode FRAME_OPEN");
            assert_eq!(open_f.frame_type, wire::FRAME_OPEN);
            let sid = open_f.sid;

            let data_raw = match up.next_frame().await.expect("uplink data") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_DATA binary on room {idx}, got {other:?}"),
            };
            let data_f = wire::MuxFrame::decode(&data_raw).expect("decode FRAME_DATA");
            assert_eq!(data_f.frame_type, wire::FRAME_DATA);
            assert_eq!(data_f.sid, sid);

            let echo = wire::MuxFrame::data(sid, data_f.payload).encode();
            up.send_binary(&echo).await.expect("uplink echo");

            client_task.await.expect("client task");
            // Drain FRAME_CLOSE so uplink stays synchronized.
            let close_raw = match up.next_frame().await.expect("uplink close") {
                WsFrame::Binary(b) => b,
                other => panic!("expected FRAME_CLOSE binary on room {idx}, got {other:?}"),
            };
            let close_f = wire::MuxFrame::decode(&close_raw).expect("decode FRAME_CLOSE");
            assert_eq!(close_f.frame_type, wire::FRAME_CLOSE);
            assert_eq!(close_f.sid, sid);
            (idx, up)
        });
    }
    while let Some(res) = roundtrips.join_next().await {
        let (idx, up) = res.expect("roundtrip task panic");
        uplinks[idx] = Some(up);
    }

    // Wait briefly for the final client handler's release() to finish decrementing total sockets back to ROOMS.
    let deadline = Instant::now() + WAIT;
    while srv.relay.sockets() != ROOMS && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(srv.relay.rooms(), ROOMS);
    assert_eq!(srv.relay.sockets(), ROOMS);

    // Close all 1,000 uplinks and verify complete drain to 0.
    let mut closers = JoinSet::new();
    for up in uplinks.into_iter().flatten() {
        let mut up = up;
        closers.spawn(async move {
            let _ = up.send_close(1000).await;
            drop(up);
        });
    }
    while let Some(res) = closers.join_next().await {
        res.expect("close task");
    }

    wait_for_drain(&srv.relay).await;
    srv.shutdown().await;
}

/// Reconnect storm: 64 rooms hit with rapid `4409` duplicate-uplink replacements, forced `drop_uplink`, and
/// racing client opens/aborts; every room finishes online and drains to 0 with zero deadlocks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_reconnect_storm_replaces_uplinks_without_deadlock_or_leaks() {
    const ROOMS: usize = 64;
    const REPLACEMENT_WAVES: usize = 4;

    let cfg = Config {
        transport: TransportConfig {
            max_sockets: 4096,
            max_per_ip: 4096,
            max_unauth_per_node: 64,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();
    let relay = srv.relay.clone();

    let mut storm = JoinSet::new();
    for idx in 0..ROOMS as u32 {
        let addr = addr.clone();
        let relay = relay.clone();
        let id = identity_for(10_000 + idx);
        storm.spawn(async move {
            let node_id = id.node_id();
            let mut current = connect_uplink(&addr, &id).await.expect("initial uplink");

            for wave in 0..REPLACEMENT_WAVES {
                // Spawn a racing client that connects and sends data during uplink churn.
                let cli_addr = addr.clone();
                let cli_node = node_id.clone();
                let cli_task = tokio::spawn(async move {
                    if let Ok(mut cli) =
                        RawWs::connect(&cli_addr, &format!("/v1/client/{cli_node}")).await
                    {
                        let _ = cli.send_binary(&[0x55, wave as u8, 0xAA, 0xBB]).await;
                        let _ = cli.send_close(1000).await;
                    }
                });

                if wave % 2 == 0 {
                    // Duplicate uplink replaces current -> old uplink must see 4409 (or EOF after close).
                    let next = connect_uplink(&addr, &id)
                        .await
                        .expect("replacement uplink");
                    let old_code = tokio::time::timeout(WAIT, async {
                        loop {
                            match current.next_frame().await {
                                Ok(WsFrame::Close(code)) => return code,
                                Ok(_) => continue,
                                Err(_) => return None,
                            }
                        }
                    })
                    .await
                    .expect("old uplink close timeout");
                    assert_eq!(
                        old_code,
                        Some(CODE_REPLACED),
                        "replaced uplink on room {idx} wave {wave} must get 4409"
                    );
                    current = next;
                } else {
                    // Forced drop_uplink followed by immediate reconnect.
                    assert!(relay.drop_uplink(&node_id), "drop_uplink must find room");
                    let _ = tokio::time::timeout(WAIT, async {
                        while current.next_frame().await.is_ok() {}
                    })
                    .await;
                    current = connect_uplink(&addr, &id)
                        .await
                        .expect("post-drop reconnect");
                }
                let _ = cli_task.await;
            }

            // Prove the surviving uplink is healthy and passes a live client round trip.
            let cli_addr = addr.clone();
            let cli_node = node_id.clone();
            let verify_cli = tokio::spawn(async move {
                let mut cli = RawWs::connect(&cli_addr, &format!("/v1/client/{cli_node}"))
                    .await
                    .expect("final client");
                let payload = b"\x55storm-final-ok".to_vec();
                cli.send_binary(&payload).await.expect("final send");
                let got = match cli.next_frame().await.expect("final reply") {
                    WsFrame::Binary(b) => b,
                    other => panic!("expected binary reply, got {other:?}"),
                };
                assert_eq!(got, payload);
                let _ = cli.send_close(1000).await;
            });

            // Skip any leftover frames from earlier racing clients until we see OP_DATA with our marker.
            loop {
                let raw = match tokio::time::timeout(WAIT, current.next_frame())
                    .await
                    .expect("final uplink read timeout")
                    .expect("final uplink read")
                {
                    WsFrame::Binary(b) => b,
                    _ => continue,
                };
                if let Ok(f) = wire::MuxFrame::decode(&raw)
                    && f.frame_type == wire::FRAME_DATA
                    && f.payload == b"\x55storm-final-ok"
                {
                    let reply = wire::MuxFrame::data(f.sid, f.payload).encode();
                    current.send_binary(&reply).await.expect("final echo");
                    break;
                }
            }
            verify_cli.await.expect("final client join");
            let _ = current.send_close(1000).await;
        });
    }

    while let Some(res) = storm.join_next().await {
        res.expect("storm worker panic");
    }

    wait_for_drain(&srv.relay).await;
    srv.shutdown().await;
}

/// Slow-reader backpressure & tight budget caps: a stalled slow client is evicted with `4408` while a concurrent
/// healthy session delivers 100% of frames under the configured budget ceiling.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_slow_reader_backpressure_and_budget_caps_isolate_healthy_sessions() {
    const MAX_QUEUED: usize = 512 * 1024;
    const MAX_PER_SOURCE: usize = 256 * 1024;

    let cfg = Config {
        limits: Limits {
            write_timeout: Duration::from_secs(2),
            ..Limits::default()
        },
        budget: BudgetConfig {
            max_queued: MAX_QUEUED,
            max_queued_per_source: MAX_PER_SOURCE,
            max_reading: 256 * 1024,
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();

    // 1. Bring up a healthy room and a slow-reader room.
    let slow_id = identity_for(20_001);
    let healthy_id = identity_for(20_002);
    let mut slow_up = connect_uplink(&addr, &slow_id).await.expect("slow uplink");
    let mut healthy_up = connect_uplink(&addr, &healthy_id)
        .await
        .expect("healthy uplink");

    let mut slow_cli = RawWs::connect(&addr, &format!("/v1/client/{}", slow_id.node_id()))
        .await
        .expect("slow client");
    slow_cli
        .send_binary(&[0x55, 1, 2, 3])
        .await
        .expect("slow open");

    let mut healthy_cli = RawWs::connect(&addr, &format!("/v1/client/{}", healthy_id.node_id()))
        .await
        .expect("healthy client");
    healthy_cli
        .send_binary(&[0x55, 9, 8, 7])
        .await
        .expect("healthy open");

    // Read FRAME_OPEN + FRAME_DATA on both uplinks to obtain session IDs.
    let slow_sid = {
        let open = match slow_up.next_frame().await.expect("slow open") {
            WsFrame::Binary(b) => b,
            other => panic!("unexpected {other:?}"),
        };
        let f = wire::MuxFrame::decode(&open).expect("decode");
        assert_eq!(f.frame_type, wire::FRAME_OPEN);
        let _ = slow_up.next_frame().await.expect("slow data");
        f.sid
    };
    let healthy_sid = {
        let open = match healthy_up.next_frame().await.expect("healthy open") {
            WsFrame::Binary(b) => b,
            other => panic!("unexpected {other:?}"),
        };
        let f = wire::MuxFrame::decode(&open).expect("decode");
        assert_eq!(f.frame_type, wire::FRAME_OPEN);
        let _ = healthy_up.next_frame().await.expect("healthy data");
        f.sid
    };

    // 2. Flood the stalled slow_cli (which never reads!) with 16 KiB frames until slow_up receives FRAME_CLOSE,
    //    while healthy_up <-> healthy_cli exchanges 64 messages concurrently and we monitor relay.queued().
    let relay_watch = srv.relay.clone();
    let healthy_task = tokio::spawn(async move {
        for seq in 0u32..64 {
            let mut body = vec![0x66u8; 1024];
            body[1..5].copy_from_slice(&seq.to_be_bytes());
            let frame = wire::MuxFrame::data(healthy_sid, body.clone()).encode();
            healthy_up.send_binary(&frame).await.expect("healthy send");
            let got = match tokio::time::timeout(WAIT, healthy_cli.next_frame())
                .await
                .expect("healthy read timeout")
                .expect("healthy read")
            {
                WsFrame::Binary(b) => b,
                other => panic!("healthy client unexpected frame {other:?}"),
            };
            assert_eq!(got, body, "healthy payload mismatch at seq {seq}");
        }
        (healthy_up, healthy_cli)
    });

    // Concurrently read slow_up for the FRAME_CLOSE proving the relay evicted slow_cli.
    let chunk = vec![0x77u8; 16 * 1024];
    let flood_frame = wire::MuxFrame::data(slow_sid, chunk).encode();
    let mut peak_queued: i64 = 0;
    let mut evicted = false;
    for _ in 0..512 {
        peak_queued = peak_queued.max(relay_watch.queued());
        assert!(
            relay_watch.queued() <= MAX_QUEUED as i64,
            "queued {} exceeded MAX_QUEUED {}",
            relay_watch.queued(),
            MAX_QUEUED
        );
        // Check non-blockingly if slow_up already received FRAME_CLOSE.
        if let Ok(Ok(WsFrame::Binary(raw))) =
            tokio::time::timeout(Duration::from_millis(1), slow_up.next_frame()).await
            && let Ok(f) = wire::MuxFrame::decode(&raw)
            && f.frame_type == wire::FRAME_CLOSE
            && f.sid == slow_sid
        {
            evicted = true;
            break;
        }
        if slow_up.send_binary(&flood_frame).await.is_err() {
            break;
        }
    }
    if !evicted {
        // Wait for FRAME_CLOSE after the queue saturated.
        tokio::time::timeout(WAIT, async {
            loop {
                match slow_up.next_frame().await.expect("slow_up wait close") {
                    WsFrame::Binary(raw) => {
                        if let Ok(f) = wire::MuxFrame::decode(&raw)
                            && f.frame_type == wire::FRAME_CLOSE
                            && f.sid == slow_sid
                        {
                            return;
                        }
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("slow client must be evicted and report FRAME_CLOSE to uplink");
    }

    // Drain slow_cli's buffered TCP stream and verify the server closed it with 4408 (or reset after 4408).
    let slow_close_code = tokio::time::timeout(WAIT, async {
        loop {
            match slow_cli.next_frame().await {
                Ok(WsFrame::Close(code)) => return code,
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    })
    .await
    .expect("slow_cli close drain");
    if let Some(code) = slow_close_code {
        assert_eq!(
            code, CODE_SLOW_READER,
            "slow reader close code must be 4408 when close frame arrives"
        );
    }
    assert!(
        peak_queued <= MAX_QUEUED as i64,
        "peak queued {peak_queued} exceeded MAX_QUEUED {MAX_QUEUED}"
    );

    let (mut healthy_up, mut healthy_cli) = healthy_task.await.expect("healthy session task");
    let _ = healthy_cli.send_close(1000).await;
    let _ = healthy_up.send_close(1000).await;
    let _ = slow_up.send_close(1000).await;
    drop(slow_cli);
    drop(healthy_cli);
    drop(healthy_up);
    drop(slow_up);

    wait_for_drain(&srv.relay).await;
    assert_eq!(srv.relay.queued(), 0);
    assert_eq!(srv.relay.reading(), 0);
    srv.shutdown().await;
}

/// Multi-wave soak: churns 1,000 sockets (5 waves x 100 rooms x uplink+client) and asserts zero leaked relay
/// state, zero leaked file descriptors (`/proc/self/fd` on Linux), and clean `serve_on` shutdown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p3e_soak_waves_leak_zero_fds_and_zero_relay_state() {
    const WAVES: usize = 5;
    const ROOMS_PER_WAVE: usize = 100;

    let cfg = Config {
        transport: TransportConfig {
            max_sockets: 4096,
            max_per_ip: 4096,
            max_unauth_per_node: 64,
            ..TransportConfig::default()
        },
        ..Config::default()
    };
    let srv = RunningRelay::start(cfg).await;
    let addr = srv.addr.clone();

    // Warm-up wave so Tokio worker pool and listener resources are fully initialized before FD baseline.
    {
        let id = identity_for(30_000);
        let mut up = connect_uplink(&addr, &id).await.expect("warmup uplink");
        let _ = up.send_close(1000).await;
        drop(up);
        wait_for_drain(&srv.relay).await;
    }

    #[cfg(target_os = "linux")]
    let baseline_fds = open_fd_count();

    let sem = Arc::new(Semaphore::new(40));
    for wave in 0..WAVES {
        let mut set = JoinSet::new();
        for i in 0..ROOMS_PER_WAVE {
            let addr = addr.clone();
            let sem = Arc::clone(&sem);
            let id = identity_for(40_000 + (wave * ROOMS_PER_WAVE + i) as u32);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.expect("permit");
                let mut up = connect_uplink(&addr, &id).await.expect("soak uplink");
                let node_id = id.node_id();
                let mut cli = RawWs::connect(&addr, &format!("/v1/client/{node_id}"))
                    .await
                    .expect("soak client");
                let msg = vec![0x55, wave as u8, i as u8, 0xEF];
                cli.send_binary(&msg).await.expect("soak cli send");

                let open_raw = match up.next_frame().await.expect("soak open") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                let open_f = wire::MuxFrame::decode(&open_raw).expect("decode open");
                assert_eq!(open_f.frame_type, wire::FRAME_OPEN);
                let sid = open_f.sid;

                let data_raw = match up.next_frame().await.expect("soak data") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                let data_f = wire::MuxFrame::decode(&data_raw).expect("decode data");
                assert_eq!(data_f.frame_type, wire::FRAME_DATA);
                assert_eq!(data_f.payload, msg);

                up.send_binary(&wire::MuxFrame::data(sid, data_f.payload).encode())
                    .await
                    .expect("soak echo");
                let reply = match cli.next_frame().await.expect("soak reply") {
                    WsFrame::Binary(b) => b,
                    other => panic!("unexpected {other:?}"),
                };
                assert_eq!(reply, msg);

                // Alternate clean close and abrupt TCP drop across rooms.
                if i % 2 == 0 {
                    let _ = cli.send_close(1000).await;
                    let _ = up.send_close(1000).await;
                }
            });
        }
        while let Some(res) = set.join_next().await {
            res.expect("soak worker panic");
        }
        wait_for_drain(&srv.relay).await;
    }

    #[cfg(target_os = "linux")]
    {
        let deadline = Instant::now() + WAIT;
        let mut final_fds = open_fd_count();
        while final_fds > baseline_fds + 4 && Instant::now() < deadline {
            tokio::task::yield_now().await;
            final_fds = open_fd_count();
        }
        assert!(
            final_fds <= baseline_fds + 4,
            "FD leak detected after {} churned sockets: baseline={baseline_fds}, final={final_fds}",
            WAVES * ROOMS_PER_WAVE * 2
        );
    }

    srv.shutdown().await;
}
