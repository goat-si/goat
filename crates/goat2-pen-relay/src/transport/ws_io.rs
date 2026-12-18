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
                        "received invalid close payload: invalid status code {}",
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
            let _ = self.conn.write_close(code, reason).await;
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
mod tests {
    use tokio::io::DuplexStream;

    use super::*;
    use crate::budget::{BudgetConfig, Pool, Source};
    use crate::contract::{ANSWER_LEN, MESSAGE_MAX};

    fn budget(max_reading: usize) -> (Arc<Pool>, Budget) {
        let pool = Arc::new(Pool::new(&BudgetConfig {
            max_reading,
            ..BudgetConfig::default()
        }));
        (
            Arc::clone(&pool),
            Budget::new(pool, Arc::new(Source::default())),
        )
    }

    /// A relay socket on one end of an in-memory connection; the test speaks on the other.
    fn pair(max_reading: usize) -> (Arc<Pool>, Arc<WsConn>, WsReader, DuplexStream, Arc<Abort>) {
        let (ours, theirs) = tokio::io::duplex(1 << 22);
        let (pool, b) = budget(max_reading);
        let abort = Abort::new();
        let (conn, reader) = split(ours, b, Arc::clone(&abort));
        (pool, conn, reader, theirs, abort)
    }

    /// A masked client frame.
    fn frame(b0: u8, payload: &[u8]) -> Vec<u8> {
        let key = [1u8, 2, 3, 4];
        let mut f = vec![b0];
        let n = payload.len();
        if n < 126 {
            f.push(0x80 | n as u8);
        } else if n <= 0xffff {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
        f.extend_from_slice(&key);
        f.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
        f
    }

    /// The next server frame on the test's end: opcode and payload.
    async fn server_frame(s: &mut DuplexStream) -> (u8, Vec<u8>) {
        let mut h = [0u8; 2];
        s.read_exact(&mut h).await.unwrap();
        let len = match h[1] {
            126 => {
                let mut e = [0u8; 2];
                s.read_exact(&mut e).await.unwrap();
                usize::from(u16::from_be_bytes(e))
            }
            127 => {
                let mut e = [0u8; 8];
                s.read_exact(&mut e).await.unwrap();
                u64::from_be_bytes(e) as usize
            }
            n => usize::from(n),
        };
        let mut p = vec![0u8; len];
        s.read_exact(&mut p).await.unwrap();
        (h[0] & 0x0f, p)
    }

    #[tokio::test]
    async fn messages_arrive_whole_across_fragments_and_pings_are_answered_on_the_way() {
        let (pool, _conn, mut rd, mut peer, _) = pair(32 << 20);
        let mut bytes = frame(0x01, b"pi");
        bytes.extend(frame(0x80 | OP_PING, b"x"));
        bytes.extend(frame(0x80, b"ng"));
        peer.write_all(&bytes).await.unwrap();
        let got = rd.next_message(MESSAGE_MAX).await;
        assert_eq!(
            got,
            Read::Message {
                text: true,
                data: b"ping".to_vec(),
                charge: 0
            }
        );
        assert_eq!(server_frame(&mut peer).await, (OP_PONG, b"x".to_vec()));
        assert_eq!(pool.reading(), 0);
    }

    #[tokio::test]
    async fn the_buffer_is_charged_on_go_s_schedule_and_its_charge_goes_back() {
        let (pool, _conn, mut rd, mut peer, _) = pair(1 << 30);
        peer.write_all(&frame(0x82, &vec![7; 300 << 10]))
            .await
            .unwrap();
        match rd.next_message(MESSAGE_MAX).await {
            Read::Message { data, charge, .. } => {
                assert_eq!(data.len(), 300 << 10);
                assert!(data.iter().all(|b| *b == 7));
                // 300 KiB sit in the 416 KiB buffer: 308 KiB past the allowance.
                assert_eq!(charge, 308 << 10);
                assert_eq!(pool.reading(), 308 << 10);
                assert!(data.capacity() >= 416 << 10);
                rd.release(charge);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(pool.reading(), 0);
    }

    #[tokio::test]
    async fn a_declared_frame_allocates_only_what_arrived_and_was_charged() {
        // A frame declaring 1 MiB of which 200 KiB arrived holds the 208 KiB buffer Go would, charged.
        let (pool, _conn, mut rd, mut peer, abort) = pair(1 << 30);
        let full = frame(0x82, &vec![1; 1 << 20]);
        peer.write_all(&full[..14 + (200 << 10)]).await.unwrap();
        let read = tokio::spawn(async move { rd.next_message(MESSAGE_MAX).await });
        for _ in 0..5000 {
            if pool.reading() == 100 << 10 {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll (5 s) of a counter with no change notification
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(
            pool.reading(),
            100 << 10,
            "the 208 KiB buffer, charged past the allowance"
        );
        abort.abort();
        assert_eq!(read.await.unwrap(), Read::Gone);
        assert_eq!(pool.reading(), 0);
    }

    #[tokio::test]
    async fn an_unauthenticated_uplink_s_long_message_is_read_to_97_bytes() {
        let (_, _conn, mut rd, mut peer, _) = pair(32 << 20);
        peer.write_all(&frame(0x82, &[5; 1000])).await.unwrap();
        match rd.next_message(ANSWER_LEN).await {
            Read::OverLimit { text, data, charge } => {
                assert!(!text);
                assert_eq!(data, vec![5; ANSWER_LEN + 1]);
                assert_eq!(charge, 0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_message_past_the_pool_is_refused_with_nothing_charged() {
        // MaxReading 8 MiB: one source holds 1 MiB, so growing from 416 KiB to 832 KiB is refused.
        let (pool, _conn, mut rd, mut peer, _) = pair(8 << 20);
        peer.write_all(&frame(0x82, &vec![0; 900 << 10]))
            .await
            .unwrap();
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::OverBudget);
        assert_eq!(pool.reading(), 0);
    }

    #[tokio::test]
    async fn a_peer_close_is_echoed_and_ends_the_connection() {
        let (_, _conn, mut rd, mut peer, abort) = pair(32 << 20);
        let mut p = 4000u16.to_be_bytes().to_vec();
        p.push(0xff);
        peer.write_all(&frame(0x80 | OP_CLOSE, &p)).await.unwrap();
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Closed(4000));
        assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, p));
        assert!(abort.is_aborted());
    }

    #[tokio::test]
    async fn protocol_errors_write_coder_s_1002_and_nothing_after() {
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (
                frame(0xc2, &[0]),
                "received header with unexpected rsv bits set: true:false:false",
            ),
            (frame(0x83, &[]), "received unknown opcode opcode(3)"),
            (
                frame(0x89, &[0; 126]),
                "received control frame payload with invalid length: 126",
            ),
            (frame(0x09, &[]), "received fragmented control frame"),
            (
                frame(0x80, &[0]),
                "received continuation frame without text or binary frame",
            ),
            (
                [frame(0x02, &[0]), frame(0x82, &[0])].concat(),
                "received new data message without finishing the previous message",
            ),
            (
                frame(0x88, &[3]),
                "received invalid close payload: close payload \"\\x03\" too small, cannot even contain the 2 byte status code",
            ),
            (
                frame(0x88, &999u16.to_be_bytes()),
                "received invalid close payload: invalid status code StatusCode(999)",
            ),
            (
                frame(0x88, &1005u16.to_be_bytes()),
                "received invalid close payload: invalid status code StatusNoStatusRcvd",
            ),
        ];
        for (bytes, reason) in cases {
            let (_, conn, mut rd, mut peer, _) = pair(32 << 20);
            peer.write_all(&bytes).await.unwrap();
            assert_eq!(
                rd.next_message(MESSAGE_MAX).await,
                Read::Protocol,
                "{reason}"
            );
            let mut want = 1002u16.to_be_bytes().to_vec();
            want.extend_from_slice(reason.as_bytes());
            assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, want), "{reason}");
            assert!(
                conn.write_frame(OP_BINARY, b"late").await.is_err(),
                "no frame after a close"
            );
        }
    }

    #[tokio::test]
    async fn unmasked_frames_and_negative_lengths_end_the_read_without_a_close() {
        for bytes in [
            vec![0x82, 1, 0],
            vec![0x82, 0x80 | 127, 0x80, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4],
        ] {
            let (_, conn, mut rd, mut peer, _) = pair(32 << 20);
            peer.write_all(&bytes).await.unwrap();
            assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
            // Nothing was written: the next frame the peer sees is this one.
            conn.write_frame(OP_TEXT, b"x").await.unwrap();
            assert_eq!(server_frame(&mut peer).await, (OP_TEXT, b"x".to_vec()));
        }
    }

    #[tokio::test]
    async fn the_close_handshake_waits_for_the_reader_then_ends() {
        let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
        let (done, mut done_rx) = watch::channel(false);
        let reader = tokio::spawn(async move {
            rd.drain().await;
            done.send_replace(true);
        });
        let closer = {
            let conn = Arc::clone(&conn);
            tokio::spawn(async move { conn.close_handshake(4404, b"", &mut done_rx).await })
        };
        assert_eq!(
            server_frame(&mut peer).await,
            (OP_CLOSE, 4404u16.to_be_bytes().to_vec())
        );
        // Data the peer still sends is drained, then its close ends the handshake.
        peer.write_all(&frame(0x82, &[1; 10])).await.unwrap();
        peer.write_all(&frame(0x88, &4404u16.to_be_bytes()))
            .await
            .unwrap();
        reader.await.unwrap();
        closer.await.unwrap();
        assert!(abort.is_aborted());
    }

    #[tokio::test]
    async fn a_refusal_is_written_before_a_close_the_peer_already_sent() {
        let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
        peer.write_all(&frame(0x88, &4000u16.to_be_bytes()))
            .await
            .unwrap();
        refuse(&conn, &mut rd, 4401, b"relay entitlement required").await;
        let mut want = 4401u16.to_be_bytes().to_vec();
        want.extend_from_slice(b"relay entitlement required");
        assert_eq!(server_frame(&mut peer).await, (OP_CLOSE, want));
        assert!(abort.is_aborted());
    }

    #[tokio::test]
    async fn the_drain_waits_for_this_side_s_close_frame() {
        let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
        peer.write_all(&frame(0x88, &4000u16.to_be_bytes()))
            .await
            .unwrap();
        let drain = tokio::spawn(async move { rd.drain_after_close().await });
        tokio::task::yield_now().await;
        conn.write_close(4404, b"").await.unwrap();
        drain.await.unwrap();
        // The relay's close went out, the peer's was not echoed, and the connection closed.
        assert_eq!(
            server_frame(&mut peer).await,
            (OP_CLOSE, 4404u16.to_be_bytes().to_vec())
        );
        assert!(abort.is_aborted());
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_control_payload_ends_the_connection_at_its_deadline() {
        let (_, conn, mut rd, mut peer, abort) = pair(32 << 20);
        let ping = frame(0x89, b"hello");
        peer.write_all(&ping[..ping.len() - 3]).await.unwrap();
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
        assert!(abort.is_aborted());
        assert!(conn.write_frame(OP_BINARY, b"x").await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_pong_stuck_past_the_deadline_ends_the_connection() {
        // The peer never reads and the pipe holds 16 bytes: the pong cannot be written whole.
        let (ours, mut theirs) = tokio::io::duplex(16);
        let (_, b) = budget(32 << 20);
        let abort = Abort::new();
        let (conn, mut rd) = split(ours, b, Arc::clone(&abort));
        let ping = frame(0x89, &[7; 100]);
        let writer = tokio::spawn(async move {
            let _ = theirs.write_all(&ping).await;
            theirs
        });
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
        assert!(abort.is_aborted());
        assert!(conn.write_frame(OP_BINARY, b"after").await.is_err());
        drop(writer.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_pong_that_cannot_get_the_write_lock_fails_alone() {
        // A 100-byte DATA frame is stuck in a 16-byte pipe the peer does not read: it holds the write lock. A pong
        // that times out waiting for the lock fails, the connection stays, and the DATA write finishes once the peer
        // reads (coder/websocket write.go:243-248: the lock wait fails before any I/O deadline is armed).
        let (ours, mut theirs) = tokio::io::duplex(16);
        let (_, b) = budget(32 << 20);
        let abort = Abort::new();
        let (conn, _rd) = split(ours, b, Arc::clone(&abort));
        let data = {
            let conn = Arc::clone(&conn);
            tokio::spawn(async move { conn.write_frame(OP_BINARY, &[9; 100]).await })
        };
        // Proceed once the DATA write holds the lock.
        while conn.w.try_lock().is_ok() {
            tokio::task::yield_now().await;
        }
        let pong = conn.write_control(OP_PONG, b"p").await;
        assert_eq!(pong.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(
            !abort.is_aborted(),
            "a lock wait past the deadline does not end the connection"
        );
        let (op, p) = server_frame(&mut theirs).await;
        assert_eq!((op, p.len()), (OP_BINARY, 100));
        data.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn buffered_frames_are_not_read_after_an_abort() {
        let (_, _conn, mut rd, mut peer, abort) = pair(32 << 20);
        let mut bytes = frame(0x82, b"one");
        bytes.extend(frame(0x82, b"two"));
        peer.write_all(&bytes).await.unwrap();
        assert!(matches!(
            rd.next_message(MESSAGE_MAX).await,
            Read::Message { .. }
        ));
        abort.abort();
        assert_eq!(rd.next_message(MESSAGE_MAX).await, Read::Gone);
    }

    #[tokio::test]
    async fn a_cancelled_read_gives_its_charge_back() {
        let (pool, _conn, mut rd, mut peer, _) = pair(1 << 30);
        let full = frame(0x82, &vec![1; 1 << 20]);
        peer.write_all(&full[..14 + (200 << 10)]).await.unwrap();
        {
            let read = rd.next_message(MESSAGE_MAX);
            tokio::pin!(read);
            let r = tokio::time::timeout(Duration::from_millis(200), read.as_mut()).await;
            assert!(r.is_err(), "the message is not whole");
            assert_eq!(pool.reading(), 100 << 10);
        }
        assert_eq!(pool.reading(), 0, "dropping the read gave its charge back");
    }

    #[test]
    fn close_payloads_and_names_are_coder_s() {
        assert_eq!(close_payload(1005, b""), Vec::<u8>::new());
        assert_eq!(close_payload(4404, b""), 4404u16.to_be_bytes().to_vec());
        assert_eq!(
            close_payload(1002, &[b'x'; 124]),
            1011u16.to_be_bytes().to_vec()
        );
        assert_eq!(status_name(1000), "StatusNormalClosure");
        assert_eq!(status_name(1015), "StatusTLSHandshake");
        assert_eq!(status_name(1016), "StatusCode(1016)");
        assert!(valid_wire_close_code(1014) && valid_wire_close_code(4999));
        assert!(
            !valid_wire_close_code(1004)
                && !valid_wire_close_code(2999)
                && !valid_wire_close_code(5000)
        );
    }
}
