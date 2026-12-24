//! Shared harness helpers for P3-E load/soak tests (`relay_load.rs`, `relay_soak.rs`) and Gate G3 meter-state
//! interop (`g3_relay_interop.rs`).
#![allow(dead_code)]

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_relay::serve::server::{
    BuiltRelay, RelayFactory, RelayParts, ServeOptions, TlsMode, serve_on,
};
use goat2_pen_relay::{Config, NoHooks, Relay, Wiring};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

pub const WAIT: Duration = Duration::from_secs(30);
pub const CODE_REPLACED: u16 = 4409;
pub const CODE_SLOW_READER: u16 = 4408;
pub const CODE_OVER_CAP: u16 = 4430;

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
                traffic_writer: parts.traffic_writer,
                ..Wiring::default()
            },
        )?;
        let admission = Arc::new(relay.admission());
        let meter = Arc::new(relay.meter_state());
        if let Some(tx) = self.captured.lock().expect("capture lock").take() {
            let _ = tx.send(relay.clone());
        }
        Ok(BuiltRelay {
            webhooks: None,
            service: Arc::new(relay),
            admission,
            meter: Some(meter),
        })
    }
}

pub struct RunningRelay {
    pub addr: String,
    pub relay: Relay,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<Result<(), goat2_pen_relay::Error>>>,
}

impl RunningRelay {
    pub async fn start(config: Config) -> Self {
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

    pub async fn shutdown(mut self) {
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
pub struct RawWs {
    stream: TcpStream,
    buf: Vec<u8>,
    pos: usize,
    mask_seq: u32,
}

pub struct RawWsRead {
    stream: OwnedReadHalf,
    buf: Vec<u8>,
    pos: usize,
}

pub struct RawWsWrite {
    stream: OwnedWriteHalf,
    mask_seq: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WsFrame {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<u16>),
}

fn encode_client_frame(mask_seq: &mut u32, opcode: u8, payload: &[u8]) -> Vec<u8> {
    *mask_seq = mask_seq.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    let mask = mask_seq.to_be_bytes();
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
    frame
}

async fn read_exact_from<R: tokio::io::AsyncRead + Unpin>(
    stream: &mut R,
    buf: &mut Vec<u8>,
    pos: &mut usize,
    n: usize,
) -> io::Result<Vec<u8>> {
    while buf.len() - *pos < n {
        if *pos > 0 {
            buf.drain(..*pos);
            *pos = 0;
        }
        let mut tmp = [0u8; 4096];
        let got = stream.read(&mut tmp).await?;
        if got == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "WS EOF"));
        }
        buf.extend_from_slice(&tmp[..got]);
    }
    let out = buf[*pos..*pos + n].to_vec();
    *pos += n;
    if *pos == buf.len() {
        buf.clear();
        *pos = 0;
    }
    Ok(out)
}

async fn read_ws_frame<R: tokio::io::AsyncRead + Unpin>(
    stream: &mut R,
    buf: &mut Vec<u8>,
    pos: &mut usize,
) -> io::Result<(u8, Vec<u8>)> {
    let hdr = read_exact_from(stream, buf, pos, 2).await?;
    let opcode = hdr[0] & 0x0f;
    let masked = (hdr[1] & 0x80) != 0;
    let len7 = hdr[1] & 0x7f;
    let len: usize = match len7 {
        0..=125 => usize::from(len7),
        126 => {
            let b = read_exact_from(stream, buf, pos, 2).await?;
            usize::from(u16::from_be_bytes([b[0], b[1]]))
        }
        127 => {
            let b = read_exact_from(stream, buf, pos, 8).await?;
            u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as usize
        }
        _ => unreachable!(),
    };
    let mask = if masked {
        let b = read_exact_from(stream, buf, pos, 4).await?;
        Some([b[0], b[1], b[2], b[3]])
    } else {
        None
    };
    let mut payload = read_exact_from(stream, buf, pos, len).await?;
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    Ok((opcode, payload))
}

impl RawWs {
    pub async fn connect(addr: &str, path: &str) -> io::Result<Self> {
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

    pub fn into_split(self) -> (RawWsRead, RawWsWrite) {
        let (r, w) = self.stream.into_split();
        (
            RawWsRead {
                stream: r,
                buf: self.buf,
                pos: self.pos,
            },
            RawWsWrite {
                stream: w,
                mask_seq: self.mask_seq,
            },
        )
    }

    pub async fn send_binary(&mut self, payload: &[u8]) -> io::Result<()> {
        let frame = encode_client_frame(&mut self.mask_seq, 0x2, payload);
        self.stream.write_all(&frame).await
    }

    pub async fn send_text(&mut self, text: &str) -> io::Result<()> {
        let frame = encode_client_frame(&mut self.mask_seq, 0x1, text.as_bytes());
        self.stream.write_all(&frame).await
    }

    pub async fn send_close(&mut self, code: u16) -> io::Result<()> {
        let frame = encode_client_frame(&mut self.mask_seq, 0x8, &code.to_be_bytes());
        self.stream.write_all(&frame).await
    }

    pub async fn next_frame(&mut self) -> io::Result<WsFrame> {
        loop {
            let (opcode, payload) =
                read_ws_frame(&mut self.stream, &mut self.buf, &mut self.pos).await?;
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
                    let pong = encode_client_frame(&mut self.mask_seq, 0xA, &payload);
                    self.stream.write_all(&pong).await?;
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

impl RawWsRead {
    pub async fn next_frame(&mut self) -> io::Result<WsFrame> {
        loop {
            let (opcode, payload) =
                read_ws_frame(&mut self.stream, &mut self.buf, &mut self.pos).await?;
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
                0x9 | 0xA => continue,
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

impl RawWsWrite {
    pub async fn send_binary(&mut self, payload: &[u8]) -> io::Result<()> {
        let frame = encode_client_frame(&mut self.mask_seq, 0x2, payload);
        self.stream.write_all(&frame).await
    }

    pub async fn send_close(&mut self, code: u16) -> io::Result<()> {
        let frame = encode_client_frame(&mut self.mask_seq, 0x8, &code.to_be_bytes());
        self.stream.write_all(&frame).await
    }
}

pub fn identity_for(index: u32) -> PenIdentity {
    let mut sign = [0u8; 32];
    let mut noise = [0u8; 32];
    sign[..4].copy_from_slice(&index.to_le_bytes());
    sign[4] = 0xA5;
    noise[..4].copy_from_slice(&index.to_le_bytes());
    noise[4] = 0x5A;
    PenIdentity::from_seeds(sign, noise).expect("valid seed")
}

pub async fn connect_uplink(addr: &str, id: &PenIdentity) -> io::Result<RawWs> {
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
    // A racing client may open a session immediately after auth and deliver a binary mux frame before `pong`.
    loop {
        match ws.next_frame().await? {
            WsFrame::Text(ref t) if t == "pong" => return Ok(ws),
            WsFrame::Binary(_) => continue,
            other => {
                return Err(io::Error::other(format!("expected pong, got {other:?}")));
            }
        }
    }
}

pub async fn wait_for_drain(relay: &Relay) {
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
