//! One upgraded relay WebSocket: tokio-tungstenite over [`MeteredIo`], the writer behind its [`OutQueue`], and the
//! read loop that passes each message to its room (`readLoop`, `relayserver.go:1667-1697`).

use std::io;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt as _, StreamExt as _};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Control, OpCode};
use tokio_tungstenite::tungstenite::protocol::frame::{Frame, FrameHeader};
use tokio_tungstenite::tungstenite::protocol::{Role as WsRole, WebSocketConfig};

use super::ws_io::{MeteredIo, READ_CHUNK, ReadFailure, ReadState};
use crate::budget::{Abort, Budget, CLOSE_HANDSHAKE_WAIT, OutQueue, WriteFuture, WsWriter};
use crate::contract::{ANSWER_LEN, MESSAGE_MAX};
use crate::hooks::Role;
use crate::room::{Room, Sock};

/// A relay WebSocket over an upgraded connection.
pub type Ws = WebSocketStream<MeteredIo<TokioIo<Upgraded>>>;

/// The tungstenite settings: small reads (the reader hands on one message at a time), writes flushed as they go,
/// and frame and message caps that only back up [`MeteredIo`]'s (no message past [`MESSAGE_MAX`] reaches it).
pub fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .read_buffer_size(READ_CHUNK)
        .write_buffer_size(0)
        .max_message_size(Some(MESSAGE_MAX + 1))
        .max_frame_size(Some(MESSAGE_MAX + 1))
}

/// The server side of an upgraded connection, and the reader state it shares with the read loop.
pub async fn open(upgraded: Upgraded, budget: Budget, limit: usize) -> (Ws, Arc<Mutex<ReadState>>) {
    let state = ReadState::new(budget, limit);
    let io = MeteredIo::new(TokioIo::new(upgraded), Arc::clone(&state));
    let ws = WebSocketStream::from_raw_socket(io, WsRole::Server, Some(ws_config())).await;
    (ws, state)
}

/// What the writer sends through: the sink half, the socket's abort, and the reader's end (a close handshake waits
/// for the peer's close, which the reader sees).
pub struct SinkWriter {
    sink: SplitSink<Ws, Message>,
    abort: Arc<Abort>,
    reader_done: watch::Receiver<bool>,
}

impl SinkWriter {
    pub fn new(
        sink: SplitSink<Ws, Message>,
        abort: Arc<Abort>,
        reader_done: watch::Receiver<bool>,
    ) -> Self {
        SinkWriter {
            sink,
            abort,
            reader_done,
        }
    }
}

/// A close frame as coder/websocket writes it: the code and the reason bytes as given, or no payload for 1005. It goes
/// out as a raw frame, so a reason that is not UTF-8 (a peer's, echoed) and codes tungstenite would rewrite are sent
/// as they are.
fn close_message(code: u16, reason: &[u8]) -> Message {
    let mut payload = Vec::with_capacity(2 + reason.len());
    if code != 1005 {
        payload.extend_from_slice(&code.to_be_bytes());
        payload.extend_from_slice(reason);
    }
    let header = FrameHeader {
        is_final: true,
        opcode: OpCode::Control(Control::Close),
        ..FrameHeader::default()
    };
    Message::Frame(Frame::from_payload(header, payload.into()))
}

/// coder/websocket's `Close`: the close frame within five seconds, then up to five more for the peer's, then the
/// connection goes.
async fn close_handshake(
    sink: &mut SplitSink<Ws, Message>,
    abort: &Abort,
    reader_done: &mut watch::Receiver<bool>,
    code: u16,
    reason: &[u8],
) {
    let _ =
        tokio::time::timeout(CLOSE_HANDSHAKE_WAIT, sink.send(close_message(code, reason))).await;
    let _ = tokio::time::timeout(CLOSE_HANDSHAKE_WAIT, reader_done.wait_for(|d| *d)).await;
    abort.abort();
}

impl WsWriter for SinkWriter {
    fn write(&mut self, text: bool, data: Bytes) -> WriteFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let msg = if text {
                let s = tokio_tungstenite::tungstenite::Utf8Bytes::try_from(data)
                    .map_err(io::Error::other)?;
                Message::Text(s)
            } else {
                Message::Binary(data)
            };
            self.sink.send(msg).await.map_err(io::Error::other)
        })
    }

    fn close(&mut self, code: u16, reason: Bytes) -> WriteFuture<'_, ()> {
        Box::pin(async move {
            close_handshake(
                &mut self.sink,
                &self.abort,
                &mut self.reader_done,
                code,
                &reason,
            )
            .await;
        })
    }
}

/// Reads `k`'s messages into its room until the socket ends (`readLoop`). With `handle` false (a client refused when
/// it joined) messages are only read and dropped, as coder/websocket's close handshake does, until the peer's close.
pub async fn read_loop(
    room: &Arc<Room>,
    k: &Arc<Sock>,
    mut stream: SplitStream<Ws>,
    state: &Arc<Mutex<ReadState>>,
    out: &OutQueue,
    handle: bool,
) {
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        // Until it authenticates an uplink may send only its 96-byte answer.
        let pre_auth = k.role == Role::Node && !k.is_authed();
        lock().set_limit(if pre_auth { ANSWER_LEN } else { MESSAGE_MAX });
        let next = tokio::select! {
            next = stream.next() => next,
            () = k.abort.aborted() => None,
        };
        match next {
            Some(Ok(Message::Binary(data))) => {
                let done = lock().take_completed();
                let (text, charge) = done.map_or((false, 0), |c| (c.text, c.charge));
                let stop = handle && room.handle(k, text, &data, data.len(), pre_auth);
                drop(data);
                lock().release(charge);
                if stop {
                    return;
                }
            }
            Some(Ok(Message::Close(frame))) => {
                if handle {
                    // A close frame without a status is 1005, as coder/websocket reports it.
                    let code = frame.map_or(1005, |f| u16::from(f.code));
                    room.peer_gone(k, code);
                }
                return;
            }
            Some(Ok(_)) => {}
            Some(Err(_)) => {
                let failure = lock().take_failure();
                if handle {
                    match failure {
                        Some(ReadFailure::OverBudget) => room.over_budget(k.id),
                        Some(ReadFailure::OverLimit { text, head, len }) => {
                            room.handle(k, text, &head, len, pre_auth);
                        }
                        // coder/websocket writes these closes itself, ahead of the queue, then the reader fails.
                        Some(ReadFailure::Protocol(reason)) => {
                            out.echo_close(1002, reason.as_bytes());
                            room.peer_gone(k, 1006);
                        }
                        Some(ReadFailure::Closed { code, reason }) => {
                            out.echo_close(code, &reason);
                            room.peer_gone(k, code);
                        }
                        Some(ReadFailure::Abort) | None => room.peer_gone(k, 1006),
                    }
                }
                return;
            }
            None => {
                if handle {
                    room.peer_gone(k, 1006);
                }
                return;
            }
        }
    }
}

/// Accepts the upgrade only to close it with `code` and `reason` (a refused client, or `busy` under memory pressure),
/// reading and dropping what the peer sends meanwhile, as Go's `ws.Close` does.
pub async fn close_with(upgraded: Upgraded, budget: Budget, code: u16, reason: &str) {
    let (ws, state) = open(upgraded, budget, MESSAGE_MAX).await;
    let (mut sink, mut stream) = ws.split();
    let abort = Abort::new();
    let (done_tx, mut done_rx) = watch::channel(false);
    let reader = {
        let abort = Arc::clone(&abort);
        async move {
            loop {
                let next = tokio::select! {
                    next = stream.next() => next,
                    () = abort.aborted() => None,
                };
                match next {
                    Some(Ok(Message::Binary(_))) => {
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(c) = st.take_completed() {
                            st.release(c.charge);
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
            done_tx.send_replace(true);
        }
    };
    let writer = close_handshake(&mut sink, &abort, &mut done_rx, code, reason.as_bytes());
    tokio::join!(reader, writer);
}
