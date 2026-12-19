//! One upgraded relay WebSocket: its [`WsConn`] behind the [`OutQueue`]'s writer, and the read loop that passes
//! each message to its room (`readLoop`, `relayserver.go:1667-1697`) and then reads on until the peer's close, as
//! coder/websocket's close handshake does.

use std::io;
use std::sync::Arc;

use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tokio::sync::watch;

use super::ws_io::{self, OP_BINARY, OP_TEXT, Read, WsConn, WsReader};
use crate::budget::{Abort, Budget, WriteFuture, WsWriter};
use crate::contract::{ANSWER_LEN, MESSAGE_MAX};
use crate::hooks::Role;
use crate::room::{Room, Sock};

/// The relay side of an upgraded connection.
pub fn open(upgraded: Upgraded, budget: Budget, abort: Arc<Abort>) -> (Arc<WsConn>, WsReader) {
    ws_io::split(TokioIo::new(upgraded), budget, abort)
}

/// What the queue's writer sends through: the connection, and the reader's end (a close handshake waits for the
/// peer's close, which the reader sees).
pub struct ConnWriter {
    conn: Arc<WsConn>,
    reader_done: watch::Receiver<bool>,
}

impl ConnWriter {
    pub fn new(conn: Arc<WsConn>, reader_done: watch::Receiver<bool>) -> Self {
        ConnWriter { conn, reader_done }
    }
}

impl WsWriter for ConnWriter {
    fn write(&mut self, text: bool, data: Box<[u8]>) -> WriteFuture<'_, io::Result<()>> {
        Box::pin(async move {
            let op = if text { OP_TEXT } else { OP_BINARY };
            self.conn.write_frame(op, &data).await
        })
    }

    fn close(&mut self, code: u16) -> WriteFuture<'_, ()> {
        Box::pin(async move {
            self.conn
                .close_handshake(code, b"", &mut self.reader_done)
                .await;
        })
    }
}

/// Reads `k`'s messages into its room until the room or the peer ends the socket (`readLoop`), then reads and drops
/// the rest until the peer's close, an error or the abort (`waitCloseHandshake`). With `handle` false (a client
/// refused when it joined) nothing reaches the room.
pub async fn read_loop(room: &Arc<Room>, k: &Arc<Sock>, rd: &mut WsReader, handle: bool) {
    let mut handling = handle;
    while handling {
        // Until it authenticates an uplink may send only its 96-byte answer.
        let pre_auth = k.role == Role::Node && !k.is_authed();
        let limit = if pre_auth { ANSWER_LEN } else { MESSAGE_MAX };
        match rd.next_message(limit).await {
            Read::Message { text, data, charge } => {
                let stop = room.handle(k, text, &data, data.len(), pre_auth);
                drop(data);
                rd.release(charge);
                handling = !stop;
            }
            Read::OverLimit { text, data, charge } => {
                room.handle(k, text, &data, data.len(), pre_auth);
                drop(data);
                rd.release(charge);
                handling = false;
            }
            Read::OverBudget => {
                room.over_budget(k.id);
                handling = false;
            }
            // The reader wrote the 1002 close; the read failed as coder/websocket's does (no close status).
            Read::Protocol => {
                room.peer_gone(k, 1006);
                handling = false;
            }
            Read::Closed(code) => {
                room.peer_gone(k, code);
                return;
            }
            // The read failed (Go's `closeCode` of a read error is 1006). The close handshake still drains after this
            // side's close: a reader that only lost its pong's turn at the write lock is alive, and Go's
            // `waitCloseHandshake` reads it. A dead or aborted connection ends the drain at once.
            Read::Gone => {
                room.peer_gone(k, 1006);
                handling = false;
            }
        }
    }
    rd.drain_after_close().await;
}

/// Accepts the upgrade only to close it with `code` and `reason` (a refused client, or `busy` under memory pressure),
/// reading and dropping what the peer sends meanwhile, as Go's `ws.Close` does.
pub async fn close_with(upgraded: Upgraded, budget: Budget, code: u16, reason: &str) {
    let abort = Abort::new();
    let (conn, mut rd) = open(upgraded, budget, abort);
    ws_io::refuse(&conn, &mut rd, code, reason.as_bytes()).await;
}
