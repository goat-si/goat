//! The WebSocket after the upgrade, framed by the relay itself as coder/websocket v1.8.14 frames it for Go's relay
//! (`read.go`, `write.go`, `close.go`, `frame.go`), with the read buffer of Go's `readMessage` (`outq.go:133-190`).
//!
//! - [`WsReader`] reads one message at a time into a buffer that grows on Go's schedule (4 KiB, 104 KiB, then
//!   doubling up to the limit plus one byte), charging the large-read pool for each step before it allocates it
//!   ([`ReadMeter`]). That buffer is the only copy, so what the pool counts is what the relay holds. A message past its
//!   limit is read up to the limit plus one byte and handed over as such, as Go reads it.
//! - Each frame gets coder/websocket's checks in its order and with its error texts. A protocol error writes a 1002
//!   close with that reason; a negative length or an unmasked frame ends the read with no close frame.
//! - Control frames are handled while reading, as coder/websocket does: a ping is answered with a pong written within
//!   five seconds (the reader waits for it, so pongs never pile up), a close is echoed with its code and reason and
//!   ends the connection, and a control payload must arrive within five seconds.
//! - [`WsConn`] writes frames under one lock and keeps coder/websocket's close state: after a close frame is sent no
//!   other frame goes out, and once a close was both sent and received the connection is closed.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::watch;

use crate::budget::{Abort, Budget, CLOSE_HANDSHAKE_WAIT, ReadMeter};

/// A read half of the connection.
pub type BoxRead = Box<dyn AsyncRead + Send + Unpin>;
/// A write half of the connection.
pub type BoxWrite = Box<dyn AsyncWrite + Send + Unpin>;

pub const OP_CONTINUATION: u8 = 0;
pub const OP_TEXT: u8 = 1;
pub const OP_BINARY: u8 = 2;
pub const OP_CLOSE: u8 = 8;
pub const OP_PING: u8 = 9;
pub const OP_PONG: u8 = 10;

/// The reader's buffer (coder/websocket's buffered reader, 4 KiB).
pub const READ_CHUNK: usize = 4 << 10;
/// The largest control frame payload (`maxControlPayload`).
pub const MAX_CONTROL_PAYLOAD: u64 = 125;
/// How long a control frame's payload, and a control frame write, may take (coder/websocket's five seconds).
pub const CONTROL_WAIT: Duration = Duration::from_secs(5);

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "websocket closed")
}

#[derive(Debug, Default)]
struct CloseState {
    sent: bool,
    received: bool,
}

/// The write side of a relay WebSocket and its close state (coder/websocket's `writeFrame`, `writeClose`, `Close`).
pub struct WsConn {
    w: tokio::sync::Mutex<BoxWrite>,
    state: Mutex<CloseState>,
    /// Someone is closing the connection (`casClosing`).
    closing: AtomicBool,
    abort: Arc<Abort>,
    /// Woken when a close frame has gone out.
    close_sent: tokio::sync::Notify,
}

impl std::fmt::Debug for WsConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsConn").finish_non_exhaustive()
    }
}

/// A server frame header (unmasked) for a payload of `len` bytes.
fn frame_header(opcode: u8, len: usize) -> Vec<u8> {
    let mut h = Vec::with_capacity(10);
    h.push(0x80 | opcode);
    if len < 126 {
        h.push(len as u8);
    } else if len <= 0xffff {
        h.push(126);
        h.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        h.push(127);
        h.extend_from_slice(&(len as u64).to_be_bytes());
    }
    h
}

/// A close frame's payload as coder/websocket writes it: none for 1005, else the code and the reason, or 1011 alone
/// when the reason does not fit (`CloseError.bytes`).
pub fn close_payload(code: u16, reason: &[u8]) -> Vec<u8> {
    if code == 1005 {
        return Vec::new();
    }
    let (code, reason) =
        if reason.len() > MAX_CONTROL_PAYLOAD as usize - 2 || !valid_wire_close_code(code) {
            (1011, &[][..])
        } else {
            (code, reason)
        };
    let mut p = code.to_be_bytes().to_vec();
    p.extend_from_slice(reason);
    p
}

impl WsConn {
    pub fn new(w: BoxWrite, abort: Arc<Abort>) -> Arc<WsConn> {
        Arc::new(WsConn {
            w: tokio::sync::Mutex::new(w),
            state: Mutex::new(CloseState::default()),
            closing: AtomicBool::new(false),
            abort,
            close_sent: tokio::sync::Notify::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, CloseState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Marks the connection as closing and reports whether someone already was (`casClosing`).
    fn cas_closing(&self) -> bool {
        self.closing.swap(true, Ordering::SeqCst)
    }

    /// One whole frame (`writeFrame`). Nothing goes out once a close frame was sent or the connection is gone.
    pub async fn write_frame(&self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let write = async {
            let mut w = self.w.lock().await;
            self.write_locked(&mut w, opcode, payload).await
        };
        tokio::select! {
            biased;
            () = self.abort.aborted() => Err(closed()),
            r = write => r,
        }
    }

    /// The frame itself, with the write lock held.
    async fn write_locked(&self, w: &mut BoxWrite, opcode: u8, payload: &[u8]) -> io::Result<()> {
        if self.state().sent || self.abort.is_aborted() {
            return Err(closed());
        }
        let mut head = frame_header(opcode, payload.len());
        if payload.len() <= READ_CHUNK {
            head.extend_from_slice(payload);
            w.write_all(&head).await?;
        } else {
            w.write_all(&head).await?;
            w.write_all(payload).await?;
        }
        w.flush().await?;
        if opcode == OP_CLOSE {
            let received = {
                let mut st = self.state();
                st.sent = true;
                st.received
            };
            self.close_sent.notify_waiters();
            if received && !self.cas_closing() {
                self.abort.abort();
            }
        }
        Ok(())
    }

    /// A control frame within five seconds, waiting for the write lock included (`writeControl`).
    pub async fn write_control(&self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        self.write_control_until(tokio::time::Instant::now() + CONTROL_WAIT, opcode, payload)
            .await
    }

    /// A control frame by `deadline` (`writeFrame` under `writeControl`'s context). Missing it while waiting for the
    /// write lock fails this frame only: the frame being written keeps its own time. Missing it once this frame's
    /// bytes are going out closes the connection, as coder/websocket closes one whose write deadline passed, so a
    /// frame left half written is never followed by another.
    pub async fn write_control_until(
        &self,
        deadline: tokio::time::Instant,
        opcode: u8,
        payload: &[u8],
    ) -> io::Result<()> {
        let timed_out = || Err(io::Error::from(io::ErrorKind::TimedOut));
        let lock = tokio::select! {
            biased;
            () = self.abort.aborted() => return Err(closed()),
            l = tokio::time::timeout_at(deadline, self.w.lock()) => l,
        };
        let Ok(mut w) = lock else {
            return timed_out();
        };
        let write = tokio::select! {
            biased;
            () = self.abort.aborted() => return Err(closed()),
            r = tokio::time::timeout_at(deadline, self.write_locked(&mut w, opcode, payload)) => r,
        };
        match write {
            Ok(r) => r,
            Err(_) => {
                self.abort.abort();
                timed_out()
            }
        }
    }

    /// Resolves once a close frame has gone out or the connection is gone.
    pub async fn close_sent(&self) {
        loop {
            let sent = self.close_sent.notified();
            tokio::pin!(sent);
            sent.as_mut().enable();
            if self.state().sent || self.abort.is_aborted() {
                return;
            }
            tokio::select! {
                () = sent => {}
                () = self.abort.aborted() => return,
            }
        }
    }

    /// A close frame (`writeClose`): a connection already closed is not an error.
    pub async fn write_close(&self, code: u16, reason: &[u8]) -> io::Result<()> {
        match self
            .write_control(OP_CLOSE, &close_payload(code, reason))
            .await
        {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            r => r,
        }
    }

    /// `Close`: unless someone else is closing, the close frame, then up to five seconds for the reader to see the
    /// peer's close (`reader_done`), then the connection goes.
    pub async fn close_handshake(
        &self,
        code: u16,
        reason: &[u8],
        reader_done: &mut watch::Receiver<bool>,
    ) {
        if self.cas_closing() {
            return;
        }
        if self.write_close(code, reason).await.is_err() {
            // `closeHandshake` returns at once when the close frame cannot be written.
            self.abort.abort();
            return;
        }
        let _ = tokio::time::timeout(CLOSE_HANDSHAKE_WAIT, reader_done.wait_for(|d| *d)).await;
        self.abort.abort();
    }
}

/// coder/websocket's names for close codes (its generated `StatusCode.String`).
fn status_name(code: u16) -> String {
    const NAMES: [&str; 16] = [
        "StatusNormalClosure",
        "StatusGoingAway",
        "StatusProtocolError",
        "StatusUnsupportedData",
        "statusReserved",
        "StatusNoStatusRcvd",
        "StatusAbnormalClosure",
        "StatusInvalidFramePayloadData",
        "StatusPolicyViolation",
        "StatusMessageTooBig",
        "StatusMandatoryExtension",
        "StatusInternalError",
        "StatusServiceRestart",
        "StatusTryAgainLater",
        "StatusBadGateway",
        "StatusTLSHandshake",
    ];
    match code
        .checked_sub(1000)
        .and_then(|i| NAMES.get(usize::from(i)))
    {
        Some(name) => (*name).to_owned(),
        None => format!("StatusCode({code})"),
    }
}

/// Whether a close frame may carry this code (`validWireCloseCode`).
pub fn valid_wire_close_code(code: u16) -> bool {
    !matches!(code, 1004..=1006 | 1015)
        && ((1000..=1014).contains(&code) || (3000..=4999).contains(&code))
}

/// What one read of a message gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// A whole message, and the read charge it holds until it is handled.
    Message {
        text: bool,
        data: Vec<u8>,
        charge: usize,
    },
    /// A message past its limit: its first limit plus one bytes, and their charge.
    OverLimit {
        text: bool,
        data: Vec<u8>,
        charge: usize,
    },
    /// Its buffer would pass the large-read pool or the source's part of it (`errOverBudget`). Nothing stays charged.
    OverBudget,
    /// A protocol error; the 1002 close with its reason was written.
    Protocol,
    /// The peer's close, with its code (1005 when it carried none); it was echoed and the connection closed.
    Closed(u16),
    /// The connection failed, was aborted, or sent a frame coder/websocket drops without a close.
    Gone,
}

/// Why reading frames stopped.
enum End {
    Protocol,
    Closed(u16),
    Gone,
}

impl From<End> for Read {
    fn from(e: End) -> Read {
        match e {
            End::Protocol => Read::Protocol,
            End::Closed(code) => Read::Closed(code),
            End::Gone => Read::Gone,
        }
    }
}

struct Header {
    fin: bool,
    rsv: [bool; 3],
    opcode: u8,
    masked: bool,
    len: u64,
    mask: [u8; 4],
}

/// A message's read charge while it is read: given back if the read ends without handing the message over, however it
/// ends (a cancelled read included).
struct Charge {
    meter: ReadMeter,
    budget: Budget,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.meter.release(&self.budget);
    }
}

/// The read side of a relay WebSocket.
pub struct WsReader {
    r: BoxRead,
    buf: Box<[u8]>,
    pos: usize,
    end: usize,
    conn: Arc<WsConn>,
    budget: Budget,
    abort: Arc<Abort>,
    /// The data frame being read: payload left, its mask and offset, and whether it ends its message.
    left: u64,
    mask: [u8; 4],
    off: u64,
    fin: bool,
}

impl WsReader {
    pub fn new(r: BoxRead, conn: Arc<WsConn>, budget: Budget, abort: Arc<Abort>) -> WsReader {
        WsReader {
            r,
            buf: vec![0; READ_CHUNK].into_boxed_slice(),
            pos: 0,
            end: 0,
            conn,
            budget,
            abort,
            left: 0,
            mask: [0; 4],
            off: 0,
            fin: true,
        }
    }

    /// Gives back a handled message's read charge (`countRead(-readCharge(cap(data)))`).
    pub fn release(&self, charge: usize) {
        self.budget.release_read(charge);
    }

    async fn fill(&mut self) -> io::Result<()> {
        if self.pos == self.end {
            self.pos = 0;
            self.end = 0;
        }
        let read = self.r.read(&mut self.buf[self.end..]);
        let n = tokio::select! {
            biased;
            () = self.abort.aborted() => return Err(closed()),
            n = read => n?,
        };
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        self.end += n;
        Ok(())
    }

    async fn byte(&mut self) -> io::Result<u8> {
        // Nothing is read from an aborted connection, buffered bytes included (`prepareRead`).
        if self.abort.is_aborted() {
            return Err(closed());
        }
        if self.pos == self.end {
            self.fill().await?;
        }
        self.pos += 1;
        Ok(self.buf[self.pos - 1])
    }

    async fn read_exact(&mut self, out: &mut [u8]) -> io::Result<()> {
        for b in out.iter_mut() {
            *b = self.byte().await?;
        }
        Ok(())
    }

    /// Up to `n` buffered or newly read bytes, at least one.
    async fn some(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.abort.is_aborted() {
            return Err(closed());
        }
        if self.pos == self.end {
            self.fill().await?;
        }
        let take = n.min(self.end - self.pos);
        self.pos += take;
        Ok(&self.buf[self.pos - take..self.pos])
    }

    /// `readFrameHeader`.
    async fn header(&mut self) -> io::Result<Header> {
        let b0 = self.byte().await?;
        let b1 = self.byte().await?;
        let len = match b1 & 0x7f {
            126 => {
                let mut e = [0u8; 2];
                self.read_exact(&mut e).await?;
                u64::from(u16::from_be_bytes(e))
            }
            127 => {
                let mut e = [0u8; 8];
                self.read_exact(&mut e).await?;
                u64::from_be_bytes(e)
            }
            n => u64::from(n),
        };
        if len > i64::MAX as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "received negative payload length",
            ));
        }
        let masked = b1 & 0x80 != 0;
        let mut mask = [0u8; 4];
        if masked {
            self.read_exact(&mut mask).await?;
        }
        Ok(Header {
            fin: b0 & 0x80 != 0,
            rsv: [b0 & 0x40 != 0, b0 & 0x20 != 0, b0 & 0x10 != 0],
            opcode: b0 & 0x0f,
            masked,
            len,
            mask,
        })
    }

    /// `writeError`: the 1002 close carrying `reason`.
    async fn protocol_error(&mut self, reason: &str) -> End {
        let _ = self.conn.write_close(1002, reason.as_bytes()).await;
        End::Protocol
    }

    /// `readLoop`: the next data frame's header, handling control frames on the way.
    async fn next_frame(&mut self) -> Result<Header, End> {
        loop {
            let h = self.header().await.map_err(|_| End::Gone)?;
            if h.rsv.iter().any(|b| *b) {
                let [r1, r2, r3] = h.rsv;
                let reason =
                    format!("received header with unexpected rsv bits set: {r1}:{r2}:{r3}");
                return Err(self.protocol_error(&reason).await);
            }
            if !h.masked {
                return Err(End::Gone);
            }
            match h.opcode {
                OP_CLOSE | OP_PING | OP_PONG => self.control(&h).await?,
                OP_CONTINUATION | OP_TEXT | OP_BINARY => return Ok(h),
                op => {
                    let reason = format!("received unknown opcode opcode({op})");
                    return Err(self.protocol_error(&reason).await);
                }
            }
        }
    }

    /// `handleControl`.
    async fn control(&mut self, h: &Header) -> Result<(), End> {
        if h.len > MAX_CONTROL_PAYLOAD {
            let reason = format!(
                "received control frame payload with invalid length: {}",
                h.len
            );
            return Err(self.protocol_error(&reason).await);
        }
        if !h.fin {
            return Err(self
                .protocol_error("received fragmented control frame")
                .await);
        }
        // One five-second deadline covers the payload and the reply (`handleControl`'s context).
        let deadline = tokio::time::Instant::now() + CONTROL_WAIT;
        let mut p = vec![0u8; h.len as usize];
        match tokio::time::timeout_at(deadline, self.read_exact(&mut p)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err(End::Gone),
            Err(_) => {
                // An expired read deadline closes the connection.
                self.abort.abort();
                return Err(End::Gone);
            }
        }
        for (i, b) in p.iter_mut().enumerate() {
            *b ^= h.mask[i % 4];
        }
        match h.opcode {
            OP_PING => self
                .conn
                .write_control_until(deadline, OP_PONG, &p)
                .await
                .map_err(|_| End::Gone),
            OP_PONG => Ok(()),
            _ => Err(self.peer_close(&p).await),
        }
    }

    /// A peer's close (`handleControl`, `parseClosePayload`): checked, echoed unless a close was sent, and the
    /// connection closed.
    async fn peer_close(&mut self, p: &[u8]) -> End {
        let (code, reason) = match p.len() {
            0 => (1005, &[][..]),
            1 => {
                let reason = format!(
                    "received invalid close payload: close payload {} too small, cannot even contain the 2 byte status code",
                    super::http::go_quote_bytes(p)
                );
                return self.protocol_error(&reason).await;
            }
            _ => {
                let code = u16::from_be_bytes([p[0], p[1]]);
                if !valid_wire_close_code(code) {
                    let reason = format!(
                        "received invalid close payload: invalid close status code {}",
                        status_name(code)
                    );
                    return self.protocol_error(&reason).await;
                }
                (code, &p[2..])
            }
        };
        let sent = {
            let mut st = self.conn.state();
            st.received = true;
            st.sent
        };
        if !sent {
            let clean = String::from_utf8_lossy(reason);
            let _ = self.conn.write_close(code, clean.as_bytes()).await;
        }
        if !self.conn.cas_closing() {
            self.abort.abort();
        }
        End::Closed(code)
    }

    fn start(&mut self, h: &Header) {
        self.left = h.len;
        self.mask = h.mask;
        self.off = 0;
        self.fin = h.fin;
    }

    /// Up to `n` payload bytes of the current data frame, unmasked, onto `data`.
    async fn payload(&mut self, data: &mut Vec<u8>, n: usize) -> io::Result<()> {
        let n = n.min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let mask = self.mask;
        let off = self.off;
        let got = self.some(n).await?;
        let len = got.len();
        data.extend(
            got.iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[(off as usize + i) % 4]),
        );
        self.left -= len as u64;
        self.off += len as u64;
        Ok(())
    }

    /// The next message, of at most `limit` bytes (`Conn.Reader` and `readMessage` with `io.LimitReader(rd, limit+1)`).
    pub async fn next_message(&mut self, limit: usize) -> Read {
        let h = match self.next_frame().await {
            Ok(h) => h,
            Err(e) => return e.into(),
        };
        if h.opcode == OP_CONTINUATION {
            return self
                .protocol_error("received continuation frame without text or binary frame")
                .await
                .into();
        }
        let text = h.opcode == OP_TEXT;
        self.start(&h);
        let mut charge = Charge {
            meter: ReadMeter::new(limit),
            budget: self.budget.clone(),
        };
        let mut data = Vec::with_capacity(charge.meter.cap());
        let end = loop {
            if self.left == 0 {
                if self.fin {
                    break None;
                }
                match self.next_frame().await {
                    Ok(h) if h.opcode == OP_CONTINUATION => {
                        self.start(&h);
                        continue;
                    }
                    Ok(_) => {
                        break Some(
                            self.protocol_error(
                                "received new data message without finishing the previous message",
                            )
                            .await
                            .into(),
                        );
                    }
                    Err(e) => break Some(e.into()),
                }
            }
            let room = (charge.meter.cap() - data.len()).min(limit + 1 - data.len());
            if self.payload(&mut data, room).await.is_err() {
                break Some(Read::Gone);
            }
            if data.len() == limit + 1 {
                return Read::OverLimit {
                    text,
                    data,
                    charge: charge.meter.take(),
                };
            }
            let len = data.len();
            let grown = charge.meter.advance_with(len, &self.budget, |cap| {
                // The new buffer is allocated while both buffers are charged.
                data.reserve_exact(cap - len);
            });
            if grown.is_err() {
                return Read::OverBudget;
            }
        };
        match end {
            None => Read::Message {
                text,
                data,
                charge: charge.meter.take(),
            },
            // Dropping the guard gives the charge back.
            Some(r) => r,
        }
    }

    /// Reads and drops what the peer sends until its close, an error or the abort (`waitCloseHandshake`): the rest of
    /// the frame being read, then whole frames, control frames handled on the way.
    pub async fn drain(&mut self) {
        loop {
            while self.left > 0 {
                let n = usize::try_from(self.left).unwrap_or(usize::MAX);
                match self.some(n).await {
                    Ok(got) => {
                        let len = got.len() as u64;
                        self.left -= len;
                    }
                    Err(_) => return,
                }
            }
            match self.next_frame().await {
                Ok(h) => self.start(&h),
                Err(_) => return,
            }
        }
    }

    /// [`WsReader::drain`] once this side's close frame went out (or the connection is gone), as Go's relay reads
    /// nothing more after `readLoop` returns until `Close` has written its frame: a close the peer already sent must not
    /// be echoed in place of the relay's own.
    pub async fn drain_after_close(&mut self) {
        self.conn.close_sent().await;
        self.drain().await;
    }
}

/// Closes with `code` and `reason` at once and reads until the peer's close, at most five seconds, then the
/// connection goes (Go's `ws.Close(code, reason)` on a socket the relay refuses, `relayserver.go:592-607,679-684`).
pub async fn refuse(conn: &WsConn, rd: &mut WsReader, code: u16, reason: &[u8]) {
    if !conn.cas_closing() && conn.write_close(code, reason).await.is_err() {
        conn.abort.abort();
        return;
    }
    let _ = tokio::time::timeout(CLOSE_HANDSHAKE_WAIT, rd.drain()).await;
    conn.abort.abort();
}

/// The two halves of a relay WebSocket over `io`.
pub fn split<S>(io: S, budget: Budget, abort: Arc<Abort>) -> (Arc<WsConn>, WsReader)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (r, w) = tokio::io::split(io);
    let conn = WsConn::new(Box::new(w), Arc::clone(&abort));
    let reader = WsReader::new(Box::new(r), Arc::clone(&conn), budget, abort);
    (conn, reader)
}

#[cfg(test)]
#[path = "ws_io_tests.rs"]
mod tests;
