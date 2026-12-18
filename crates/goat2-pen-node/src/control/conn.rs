//! One accepted control connection, owned by whoever serves it.
//!
//! A [`ControlConn`] holds the buffered reader (bytes the client sent after its request line stay in it, so a
//! registration holder or a dial stream that takes the connection over sees them), the writer whose every write is
//! bounded by the write timeout (Go's `boundedConn`), and its control slot. The slot is released when the slot
//! value drops, so a handler that hands the connection to a long-lived holder (P2-E's `service.register`) moves
//! the slot with it ([`ControlConn::into_parts`]) and keeps it until the holder's last line is drained, as Go does.
//! [`ControlConn::take_dial_slot`] is Go's `service.dial*` rule: the stream takes a slot of the separate dial pool
//! and gives its control slot back before any network work, so 512 dials never starve the control socket.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/control.go:208-277` (`boundedConn`, the request
//! line read, `clientGone` at `:859-871`) and `servicedial.go:113-135` (the slot hand-over).

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader,
    ReadHalf, WriteHalf,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// What a control connection runs over: a Unix socket, or the Windows AF_UNIX bridge.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Io for T {}
/// A boxed [`Io`].
pub type BoxedIo = Box<dyn Io>;

/// A slot of the control pool or of the dial pool; dropping it frees the slot.
pub type Slot = OwnedSemaphorePermit;

/// The reading half, buffered.
pub struct ConnReader {
    inner: BufReader<ReadHalf<BoxedIo>>,
}

impl ConnReader {
    /// One request line, LF included, of at most `cap` bytes (LF counted) within `timeout`. A line without LF before
    /// the end, over the cap or late is an error, and Go then closes without answering.
    pub async fn read_line(&mut self, cap: usize, timeout: Duration) -> io::Result<Vec<u8>> {
        tokio::time::timeout(timeout, self.read_line_capped(cap))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "request line deadline"))?
    }

    async fn read_line_capped(&mut self, cap: usize) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let buf = self.inner.fill_buf().await?;
            if buf.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let look = &buf[..buf.len().min(cap - line.len())];
            if let Some(i) = look.iter().position(|&b| b == b'\n') {
                line.extend_from_slice(&look[..=i]);
                self.inner.consume(i + 1);
                return Ok(line);
            }
            let n = look.len();
            line.extend_from_slice(look);
            self.inner.consume(n);
            if line.len() >= cap {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "request line over the cap",
                ));
            }
        }
    }

    /// Bytes already read from the client and not consumed.
    pub fn buffered(&self) -> &[u8] {
        self.inner.buffer()
    }

    /// The buffered reader, for a holder that reads its own frames.
    pub fn inner(&mut self) -> &mut BufReader<ReadHalf<BoxedIo>> {
        &mut self.inner
    }

    /// `clientGone`: resolves when the client closes its side (or the read fails); what it sends is discarded.
    pub async fn gone(&mut self) {
        let mut buf = [0u8; 512];
        while let Ok(n) = self.inner.read(&mut buf).await {
            if n == 0 {
                return;
            }
        }
    }
}

/// The writing half; every write is bounded.
pub struct ConnWriter {
    inner: WriteHalf<BoxedIo>,
    timeout: Duration,
}

impl ConnWriter {
    /// Writes all of `bytes` within the write timeout.
    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let w = async {
            self.inner.write_all(bytes).await?;
            self.inner.flush().await
        };
        tokio::time::timeout(self.timeout, w)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "reply write deadline"))?
    }

    /// Half-closes the connection (`CloseWrite`): the client reads EOF and may still send.
    pub async fn close_write(&mut self) -> io::Result<()> {
        tokio::time::timeout(self.timeout, self.inner.shutdown())
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "reply write deadline"))?
    }

    /// The write timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The raw half, for a stream that bounds its own writes.
    pub fn inner(&mut self) -> &mut WriteHalf<BoxedIo> {
        &mut self.inner
    }
}

/// An accepted control connection and the slot it holds.
pub struct ControlConn {
    pub reader: ConnReader,
    pub writer: ConnWriter,
    slot: Option<Slot>,
    dial: Option<Slot>,
}

/// A connection taken apart by a handler that keeps it beyond its op ([`ControlConn::into_parts`]).
pub struct ConnParts {
    pub reader: ConnReader,
    pub writer: ConnWriter,
    /// The control slot (none after [`ControlConn::take_dial_slot`]); keep it until the connection is done.
    pub slot: Option<Slot>,
    /// The dial pool's slot, if one was taken.
    pub dial: Option<Slot>,
}

impl ControlConn {
    pub(crate) fn new(io: BoxedIo, slot: Slot, write_timeout: Duration) -> Self {
        let (r, w) = tokio::io::split(io);
        ControlConn {
            reader: ConnReader {
                inner: BufReader::new(r),
            },
            writer: ConnWriter {
                inner: w,
                timeout: write_timeout,
            },
            slot: Some(slot),
            dial: None,
        }
    }

    /// Writes one reply (see [`ConnWriter::write`]).
    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write(bytes).await
    }

    /// Takes a slot of the dial pool and frees the control slot; false (nothing changed) when the pool is full.
    pub fn take_dial_slot(&mut self, pool: &Arc<Semaphore>) -> bool {
        match Arc::clone(pool).try_acquire_owned() {
            Ok(p) => {
                self.dial = Some(p);
                self.slot = None;
                true
            }
            Err(_) => false,
        }
    }

    /// Whether the connection still holds a control slot.
    pub fn holds_control_slot(&self) -> bool {
        self.slot.is_some()
    }

    /// Takes the connection apart; the slots move with it.
    pub fn into_parts(self) -> ConnParts {
        ConnParts {
            reader: self.reader,
            writer: self.writer,
            slot: self.slot,
            dial: self.dial,
        }
    }
}
