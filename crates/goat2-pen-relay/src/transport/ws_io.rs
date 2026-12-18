//! The byte stream under a relay WebSocket, read the way Go's relay reads it (`readLoop` and `readMessage`,
//! `relayserver.go:1667-1697`, `outq.go:150-190`).
//!
//! [`MeteredIo`] sits between the connection and tokio-tungstenite and follows the WebSocket frames going by:
//!
//! - It hands the WebSocket at most one message at a time: bytes after a message's last frame wait until the relay has
//!   handled it and asks for the next, so the next message's limit is known when it starts, as in Go (an uplink may
//!   send only its 96-byte answer until it authenticates).
//! - It charges each message's large reads on Go's schedule ([`ReadMeter`]); a message the large-read pool cannot hold
//!   is refused ([`ReadFailure::OverBudget`], 4408).
//! - A data frame that would take its message past the limit never reaches tungstenite (which would reserve the
//!   frame's declared length): its bytes are counted here up to the limit plus one, as Go reads them, and the message
//!   is refused with its first bytes ([`ReadFailure::OverLimit`], 4403 before authentication, else 1009).
//! - Text frames go on as binary ones, so tungstenite does not check them for UTF-8; Go's relay does not either.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::budget::{Budget, ReadMeter};

/// How much the reader takes from the connection at once (Go's buffered reader, 4 KiB).
pub const READ_CHUNK: usize = 4 << 10;
/// How many bytes of a refused message the hooks see (enough for an uplink frame's header).
const HEAD_LEN: usize = 5;

/// Why a message was refused before it was whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFailure {
    /// Its read buffer would pass the large-read pool or the source's part of it (`errOverBudget`).
    OverBudget,
    /// It is longer than its limit: `len` is the limit plus one, `head` its first bytes.
    OverLimit {
        text: bool,
        head: Vec<u8>,
        len: usize,
    },
    /// A WebSocket protocol error coder/websocket answers with a 1002 close carrying this reason (`writeError`).
    Protocol(String),
    /// A frame coder/websocket refuses by dropping the connection without a close frame (a negative length, an
    /// unmasked client frame).
    Abort,
    /// The peer's close frame: its code (1005 when it carried none) and reason bytes, as coder/websocket parses it.
    Closed { code: u16, reason: Vec<u8> },
}

/// A whole message handed to the WebSocket: whether it was sent as text, and its read charge, given back once it is
/// handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completed {
    pub text: bool,
    pub charge: usize,
}

#[derive(Debug)]
struct FrameRun {
    remaining: u64,
    /// A data frame of the current message (its payload counts).
    data: bool,
    fin: bool,
    mask: Option<[u8; 4]>,
    offset: u64,
}

#[derive(Debug)]
struct MsgRun {
    text: bool,
    len: usize,
    limit: usize,
    head: Vec<u8>,
    meter: ReadMeter,
    /// Past its limit: its bytes are counted here and never handed on.
    drain: bool,
}

/// The reader's state, shared by [`MeteredIo`] and the relay's read loop.
#[derive(Debug)]
pub struct ReadState {
    budget: Budget,
    /// The limit of the next message to start.
    limit: usize,
    frame: Option<FrameRun>,
    msg: Option<MsgRun>,
    completed: Option<Completed>,
    failure: Option<ReadFailure>,
}

impl ReadState {
    pub fn new(budget: Budget, limit: usize) -> Arc<Mutex<ReadState>> {
        Arc::new(Mutex::new(ReadState {
            budget,
            limit,
            frame: None,
            msg: None,
            completed: None,
            failure: None,
        }))
    }

    /// Sets the limit of the next message (Go reads each message with the limit its socket has then).
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// The message the WebSocket just returned: its kind and charge.
    pub fn take_completed(&mut self) -> Option<Completed> {
        self.completed.take()
    }

    /// Why the read stopped, if the reader refused a message.
    pub fn take_failure(&mut self) -> Option<ReadFailure> {
        self.failure.take()
    }

    /// Gives back a whole message's read charge once it is handled (`countRead(-readCharge(cap(data)))`).
    pub fn release(&self, charge: usize) {
        self.budget.release_read(charge);
    }

    /// Follows `buf` (the bytes after what was already scanned) and reports how many of them go on to the WebSocket
    /// and how many were consumed; the two differ only once a message is past its limit. Stops after a message's last
    /// byte and before a frame header that is not whole yet.
    fn scan(&mut self, buf: &mut [u8]) -> Result<(usize, usize), ReadFailure> {
        let mut i = 0;
        let mut pass = self.msg.as_ref().is_some_and(|m| m.drain).then_some(0);
        loop {
            if let Some(f) = self.frame.as_mut() {
                let take = usize::try_from(f.remaining)
                    .unwrap_or(usize::MAX)
                    .min(buf.len() - i);
                if take == 0 && f.remaining > 0 {
                    break;
                }
                if f.data
                    && let Some(m) = self.msg.as_mut()
                {
                    let mut j = 0;
                    while m.head.len() < HEAD_LEN && j < take {
                        let off = (f.offset + j as u64) as usize;
                        m.head.push(buf[i + j] ^ f.mask.map_or(0, |k| k[off % 4]));
                        j += 1;
                    }
                    if m.drain {
                        let room = m.limit + 1 - m.len;
                        if take >= room {
                            m.len += room;
                            m.meter
                                .advance(m.len, &self.budget)
                                .map_err(|_| ReadFailure::OverBudget)?;
                            return Err(ReadFailure::OverLimit {
                                text: m.text,
                                head: m.head.clone(),
                                len: m.len,
                            });
                        }
                    }
                    m.len += take;
                    m.meter
                        .advance(m.len, &self.budget)
                        .map_err(|_| ReadFailure::OverBudget)?;
                }
                f.offset += take as u64;
                f.remaining -= take as u64;
                i += take;
                if f.remaining == 0 {
                    let ends = f.data && f.fin;
                    self.frame = None;
                    if ends && self.finish() {
                        return Ok((i, i));
                    }
                }
                continue;
            }
            let Some(h) = parse_header(&buf[i..]) else {
                break;
            };
            // A control frame is checked whole: it is at most 125 bytes once its length is valid.
            if h.opcode >= 8
                && h.len <= MAX_CONTROL_PAYLOAD
                && buf.len() - i < h.header_len + h.len as usize
            {
                break;
            }
            check_frame(&h, &buf[i..], self.msg.is_some())?;
            let data = h.opcode <= 2;
            if data && h.opcode != 0 {
                if let Some(old) = self.msg.take() {
                    self.drop_msg(old);
                }
                if let Some(stale) = self.completed.take() {
                    self.budget.release_read(stale.charge);
                }
                self.msg = Some(MsgRun {
                    text: h.opcode == 1,
                    len: 0,
                    limit: self.limit,
                    head: Vec::with_capacity(HEAD_LEN),
                    meter: ReadMeter::new(self.limit),
                    drain: false,
                });
                if h.opcode == 1 {
                    buf[i] = (buf[i] & 0xf0) | 2;
                }
            }
            let counted = data && self.msg.is_some();
            if counted
                && let Some(m) = self.msg.as_mut()
                && !m.drain
                && (m.len as u64).saturating_add(h.len) > m.limit as u64
            {
                m.drain = true;
                pass = Some(i);
            }
            self.frame = Some(FrameRun {
                remaining: h.len,
                data: counted,
                fin: h.fin,
                mask: h.mask,
                offset: 0,
            });
            i += h.header_len;
            if h.len == 0 {
                self.frame = None;
                if counted && h.fin && self.finish() {
                    return Ok((i, i));
                }
            }
        }
        Ok((pass.unwrap_or(i), i))
    }

    /// The current message's last frame ended: it is whole unless it was past its limit.
    fn finish(&mut self) -> bool {
        match self.msg.take() {
            Some(mut m) if !m.drain => {
                self.completed = Some(Completed {
                    text: m.text,
                    charge: m.meter.take(),
                });
                true
            }
            Some(m) => {
                self.msg = Some(m);
                false
            }
            None => false,
        }
    }

    fn drop_msg(&self, mut m: MsgRun) {
        m.meter.release(&self.budget);
    }
}

impl Drop for ReadState {
    fn drop(&mut self) {
        if let Some(m) = self.msg.take() {
            self.drop_msg(m);
        }
        if let Some(c) = self.completed.take() {
            self.budget.release_read(c.charge);
        }
    }
}

struct Header {
    header_len: usize,
    fin: bool,
    rsv: [bool; 3],
    opcode: u8,
    len: u64,
    mask: Option<[u8; 4]>,
}

/// A whole WebSocket frame header at the start of `b`, or None while it is incomplete (RFC 6455 section 5.2).
fn parse_header(b: &[u8]) -> Option<Header> {
    if b.len() < 2 {
        return None;
    }
    let fin = b[0] & 0x80 != 0;
    let opcode = b[0] & 0x0f;
    let masked = b[1] & 0x80 != 0;
    let len7 = b[1] & 0x7f;
    let ext = match len7 {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    let header_len = 2 + ext + if masked { 4 } else { 0 };
    if b.len() < header_len {
        return None;
    }
    let len = match len7 {
        126 => u64::from(u16::from_be_bytes([b[2], b[3]])),
        127 => u64::from_be_bytes(b[2..10].try_into().ok()?),
        n => u64::from(n),
    };
    let mask = masked.then(|| {
        let at = 2 + ext;
        [b[at], b[at + 1], b[at + 2], b[at + 3]]
    });
    Some(Header {
        header_len,
        fin,
        rsv: [b[0] & 0x40 != 0, b[0] & 0x20 != 0, b[0] & 0x10 != 0],
        opcode,
        len,
        mask,
    })
}

/// The largest control frame payload (`maxControlPayload`).
const MAX_CONTROL_PAYLOAD: u64 = 125;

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

/// Whether a peer may send this close code (`validWireCloseCode`).
pub fn valid_wire_close_code(code: u16) -> bool {
    !matches!(code, 1004..=1006 | 1015)
        && ((1000..=1014).contains(&code) || (3000..=4999).contains(&code))
}

/// coder/websocket's checks of one frame, in its order (`readFrameHeader`, `readLoop`, `handleControl`, `reader`,
/// `msgReader.read`). `frame` starts at the header and holds a control frame whole. A peer's valid close ends the
/// read as [`ReadFailure::Closed`].
fn check_frame(h: &Header, frame: &[u8], in_message: bool) -> Result<(), ReadFailure> {
    if h.len > i64::MAX as u64 {
        return Err(ReadFailure::Abort);
    }
    if h.rsv.iter().any(|b| *b) {
        let [r1, r2, r3] = h.rsv;
        return Err(ReadFailure::Protocol(format!(
            "received header with unexpected rsv bits set: {r1}:{r2}:{r3}"
        )));
    }
    let Some(mask) = h.mask else {
        return Err(ReadFailure::Abort);
    };
    match h.opcode {
        8..=10 => {
            if h.len > MAX_CONTROL_PAYLOAD {
                return Err(ReadFailure::Protocol(format!(
                    "received control frame payload with invalid length: {}",
                    h.len
                )));
            }
            if !h.fin {
                return Err(ReadFailure::Protocol(
                    "received fragmented control frame".into(),
                ));
            }
            if h.opcode != 8 {
                return Ok(());
            }
            let p: Vec<u8> = frame[h.header_len..h.header_len + h.len as usize]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ mask[i % 4])
                .collect();
            match p.len() {
                0 => Err(ReadFailure::Closed {
                    code: 1005,
                    reason: Vec::new(),
                }),
                1 => Err(ReadFailure::Protocol(format!(
                    "received invalid close payload: close payload {} too small, cannot even contain the 2 byte status code",
                    super::http::go_quote_bytes(&p)
                ))),
                _ => {
                    let code = u16::from_be_bytes([p[0], p[1]]);
                    if valid_wire_close_code(code) {
                        Err(ReadFailure::Closed {
                            code,
                            reason: p[2..].to_vec(),
                        })
                    } else {
                        Err(ReadFailure::Protocol(format!(
                            "received invalid close payload: invalid status code {}",
                            status_name(code)
                        )))
                    }
                }
            }
        }
        0 if !in_message => Err(ReadFailure::Protocol(
            "received continuation frame without text or binary frame".into(),
        )),
        1 | 2 if in_message => Err(ReadFailure::Protocol(
            "received new data message without finishing the previous message".into(),
        )),
        0..=2 => Ok(()),
        op => Err(ReadFailure::Protocol(format!(
            "received unknown opcode opcode({op})"
        ))),
    }
}

/// The connection under a relay WebSocket, read through a [`ReadState`].
pub struct MeteredIo<S> {
    inner: S,
    state: Arc<Mutex<ReadState>>,
    pending: Vec<u8>,
    pos: usize,
}

impl<S> MeteredIo<S> {
    pub fn new(inner: S, state: Arc<Mutex<ReadState>>) -> Self {
        MeteredIo {
            inner,
            state,
            pending: Vec::with_capacity(READ_CHUNK),
            pos: 0,
        }
    }

    fn lock(&self) -> MutexGuard<'_, ReadState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for MeteredIo<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if this.pos < this.pending.len() {
                let end = this.pending.len().min(this.pos + out.remaining());
                let scanned = {
                    let state = Arc::clone(&this.state);
                    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                    let r = st.scan(&mut this.pending[this.pos..end]);
                    if let Err(f) = &r {
                        st.failure = Some(f.clone());
                    }
                    r
                };
                match scanned {
                    Err(_) => return Poll::Ready(Err(io::Error::other("relay: message refused"))),
                    Ok((pass, consumed)) => {
                        out.put_slice(&this.pending[this.pos..this.pos + pass]);
                        this.pos += consumed;
                        if pass > 0 {
                            return Poll::Ready(Ok(()));
                        }
                        if consumed > 0 {
                            continue;
                        }
                    }
                }
            }
            // Need more bytes: keep any partial frame header and read after it.
            if this.pos > 0 {
                this.pending.drain(..this.pos);
                this.pos = 0;
            }
            let have = this.pending.len();
            this.pending.resize(have + READ_CHUNK, 0);
            let mut rb = ReadBuf::new(&mut this.pending[have..]);
            match Pin::new(&mut this.inner).poll_read(cx, &mut rb) {
                Poll::Pending => {
                    this.pending.truncate(have);
                    return Poll::Pending;
                }
                Poll::Ready(Err(e)) => {
                    this.pending.truncate(have);
                    return Poll::Ready(Err(e));
                }
                Poll::Ready(Ok(())) => {
                    let n = rb.filled().len();
                    this.pending.truncate(have + n);
                    if n == 0 {
                        return Poll::Ready(Ok(()));
                    }
                }
            }
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for MeteredIo<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S> MeteredIo<S> {
    /// The shared state (tests).
    pub fn state(&self) -> MutexGuard<'_, ReadState> {
        self.lock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{BudgetConfig, Pool, Source};
    use crate::contract::{ANSWER_LEN, MESSAGE_MAX};

    fn state(limit: usize) -> (Arc<Pool>, Arc<Mutex<ReadState>>) {
        let pool = Arc::new(Pool::new(&BudgetConfig::default()));
        let b = Budget::new(Arc::clone(&pool), Arc::new(Source::default()));
        (pool, ReadState::new(b, limit))
    }

    /// A masked client frame.
    fn frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [1u8, 2, 3, 4];
        let mut out = vec![if fin { 0x80 } else { 0 } | opcode];
        let n = payload.len();
        if n < 126 {
            out.push(0x80 | n as u8);
        } else if n <= 0xffff {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        out
    }

    fn scan_all(
        st: &Arc<Mutex<ReadState>>,
        bytes: &mut [u8],
    ) -> Result<(usize, usize), ReadFailure> {
        st.lock().unwrap().scan(bytes)
    }

    #[test]
    fn a_message_is_handed_on_alone_and_text_goes_on_as_binary() {
        let (_, st) = state(MESSAGE_MAX);
        let mut bytes = frame(true, 1, b"ping");
        let first = bytes.len();
        bytes.extend(frame(true, 2, b"next"));
        let (pass, consumed) = scan_all(&st, &mut bytes).unwrap();
        assert_eq!(
            (pass, consumed),
            (first, first),
            "stops after the first message"
        );
        assert_eq!(bytes[0] & 0x0f, 2, "text goes on as binary");
        let done = st.lock().unwrap().take_completed().unwrap();
        assert!(done.text);
    }

    #[test]
    fn a_fragmented_message_completes_on_its_last_frame_and_control_frames_pass() {
        let (_, st) = state(MESSAGE_MAX);
        let mut bytes = frame(false, 2, b"ab");
        bytes.extend(frame(true, 9, b"p"));
        bytes.extend(frame(true, 0, b"cd"));
        let total = bytes.len();
        assert_eq!(scan_all(&st, &mut bytes).unwrap(), (total, total));
        assert!(st.lock().unwrap().take_completed().is_some());
    }

    #[test]
    fn a_partial_header_waits_for_its_rest() {
        let (_, st) = state(MESSAGE_MAX);
        let mut bytes = frame(true, 2, &[0; 200]);
        assert_eq!(scan_all(&st, &mut bytes[..3]).unwrap(), (0, 0));
        let total = bytes.len();
        assert_eq!(scan_all(&st, &mut bytes).unwrap(), (total, total));
    }

    #[test]
    fn an_unauthenticated_uplink_s_long_message_stops_after_97_bytes() {
        let (_, st) = state(ANSWER_LEN);
        let mut bytes = frame(true, 2, &[7; 1000]);
        match scan_all(&st, &mut bytes) {
            Err(ReadFailure::OverLimit { text, head, len }) => {
                assert!(!text);
                assert_eq!(head, vec![7; 5]);
                assert_eq!(len, ANSWER_LEN + 1);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_frame_declaring_more_than_the_limit_never_reaches_the_websocket() {
        let (_, st) = state(MESSAGE_MAX);
        let mut bytes = frame(true, 2, b"x");
        // Declare 4 GiB without sending it.
        bytes[1] = 0x80 | 127;
        let mut huge = bytes[..2].to_vec();
        huge.extend_from_slice(&(4u64 << 30).to_be_bytes());
        huge.extend_from_slice(&[1, 2, 3, 4]);
        huge.extend_from_slice(&[0; 10]);
        let (pass, consumed) = scan_all(&st, &mut huge).unwrap();
        assert_eq!(pass, 0);
        assert_eq!(consumed, huge.len());
    }

    #[test]
    fn the_read_charge_follows_the_message_and_goes_back_on_drop() {
        let (pool, st) = state(MESSAGE_MAX);
        let mut bytes = frame(true, 2, &vec![0; 300 << 10]);
        let total = bytes.len();
        assert_eq!(scan_all(&st, &mut bytes).unwrap(), (total, total));
        assert!(pool.reading() > 0);
        let done = st.lock().unwrap().take_completed().unwrap();
        st.lock().unwrap().release(done.charge);
        assert_eq!(pool.reading(), 0);
        let mut partial = frame(true, 2, &vec![0; 300 << 10]);
        scan_all(&st, &mut partial[..(250 << 10)]).unwrap();
        assert!(pool.reading() > 0);
        drop(st);
        assert_eq!(pool.reading(), 0, "a dropped reader gives its charge back");
    }
}
