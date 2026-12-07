//! Opening a Pen 2 service stream to a member without a process per stream (PERF-P1-01).
//!
//! A Pen node from v1.13 opens the stream itself on op `service.dial` of its control socket (pen/protocol/CONTRACT.md
//! "Service dial"): the host connects to `control.sock`, sends one request line naming the member by node id and Noise
//! key, and the node answers one line and then carries the stream on that same connection. The node's bytes arrive raw
//! (its half-close is the stream's EOF); the host sends length-prefixed frames, a zero-length frame being its FIN, so
//! the node can tell a half-close from a dropped stream (a socket that ends without that frame aborts the session, as
//! killing a `goat2-pen pipe` did).
//!
//! Every case where the node did not open a stream falls back to the exact pipe ([open_service]): no socket, a node that
//! does not know the op (older than v1.13), a node whose stream slots are full, a node that hung up before answering,
//! Windows, GOAT2_PEN_UDS_DIAL=0 (the kill switch), and `GOAT2_PEN_RELAYS` (the pipe's relay override, which the node does not read). The pipe keeps its checks,
//! so a target the node would refuse as malformed gets the pipe's own error. A dial the node made and that failed, a
//! refusal of the member, an answer for another identity, a malformed answer and the 25 s deadline end the open
//! without a pipe: the pipe would make the same dial again.

use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use goat2_mesh::pen::{
    OpenError, PathWatch, PenChannel, PenNode, ServiceStream, ServiceTarget, open_service,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[cfg(unix)]
pub(crate) use uds::UdsStream;

/// Why no service stream opened.
#[derive(Debug, thiserror::Error)]
pub enum PenOpenError {
    /// The pipe was used and failed (goat2-mesh's own reasons).
    #[error(transparent)]
    Pipe(#[from] OpenError),
    /// The node dialed the member and failed, or refused it (`{"t":"failed"|"refused"}`).
    #[error("the Pen node could not open the stream: {0}")]
    Dial(String),
    /// The node answered for a member other than the one asked for.
    #[error("the Pen node answered for another member")]
    Identity,
    /// The node's answer was not one this host understands.
    #[error("the Pen node's service.dial answer is malformed")]
    Answer,
    /// No answer within the pipe's ready deadline.
    #[error("no service.dial answer within the deadline")]
    Deadline,
}

/// An open service stream: through the node's control socket, or through a pipe.
pub enum PenServiceStream {
    #[cfg(unix)]
    Uds(UdsStream),
    Pipe(ServiceStream),
}

impl PenServiceStream {
    /// The path the stream's session won (see goat2-mesh [ServiceStream::path]).
    pub fn path(&self) -> PathWatch {
        match self {
            #[cfg(unix)]
            PenServiceStream::Uds(s) => s.path(),
            PenServiceStream::Pipe(s) => s.path(),
        }
    }

    /// True when the stream runs through a `goat2-pen pipe` process.
    pub fn is_pipe(&self) -> bool {
        matches!(self, PenServiceStream::Pipe(_))
    }
}

impl AsyncRead for PenServiceStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            PenServiceStream::Uds(s) => Pin::new(s).poll_read(cx, buf),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for PenServiceStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            #[cfg(unix)]
            PenServiceStream::Uds(s) => Pin::new(s).poll_write(cx, data),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_write(cx, data),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            PenServiceStream::Uds(s) => Pin::new(s).poll_flush(cx),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            #[cfg(unix)]
            PenServiceStream::Uds(s) => Pin::new(s).poll_shutdown(cx),
            PenServiceStream::Pipe(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// The variable that replaces the relay list for the pipe (pen/internal/cli/trace.go envRelays, state.Env("RELAYS")).
pub fn relays_env(channel: PenChannel) -> &'static str {
    match channel {
        PenChannel::Release => "GOAT2_PEN_RELAYS",
        PenChannel::Dev => "GOAT2_DEV_PEN_RELAYS",
    }
}

/// The kill switch: GOAT2_PEN_UDS_DIAL=0 makes every stream use the pipe, as before service.dial (a rollback without a
/// new build).
pub const UDS_DIAL_ENV: &str = "GOAT2_PEN_UDS_DIAL";

/// True when the kill switch is set to 0.
pub fn uds_dial_off(var: impl Fn(&str) -> Option<String>) -> bool {
    var(UDS_DIAL_ENV).is_some_and(|v| v.trim() == "0")
}

/// True when the pipe would dial with relays from the environment instead of the node's: only the pipe reads them, so
/// the stream must go through it to keep that path.
pub fn relays_pinned(channel: PenChannel, var: impl Fn(&str) -> Option<String>) -> bool {
    var(relays_env(channel)).is_some_and(|v| !v.trim().is_empty())
}

/// Opens `service` on `target`: through the node's control socket when it can (no process), else through `binary`'s
/// pipe exactly as before.
pub async fn open_pen_service(
    node: &PenNode,
    binary: &Path,
    target: &ServiceTarget,
    service: &str,
) -> Result<PenServiceStream, PenOpenError> {
    #[cfg(unix)]
    let var = |k: &str| std::env::var(k).ok();
    if !uds_dial_off(var) && !relays_pinned(node.channel, var) {
        match uds::try_open(node, target, service, uds::Limits::default()).await {
            uds::Outcome::Open(s) => return Ok(PenServiceStream::Uds(s)),
            uds::Outcome::Failed(e) => return Err(e),
            uds::Outcome::Fallback => {}
        }
    }
    Ok(PenServiceStream::Pipe(
        open_service(node, binary, target, service).await?,
    ))
}

#[cfg(unix)]
pub(crate) mod uds {
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;

    use goat2_mesh::pen::{
        PathWatch, PenNode, READY_DEADLINE, ServiceTarget, decode_key32, parse_path_line,
        valid_service_name,
    };
    use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader, ReadBuf};
    use tokio::net::UnixStream;

    use super::PenOpenError;

    /// The answer line is read up to its LF with this cap.
    pub(crate) const ANSWER_CAP: usize = 4096;
    /// One frame carries at most this many stream bytes (the node takes up to 1 MiB).
    pub(crate) const MAX_FRAME: usize = 64 << 10;

    #[derive(Debug, Clone, Copy)]
    pub(crate) struct Limits {
        /// Connecting and sending the request; past it the pipe is used.
        pub(crate) connect: Duration,
        /// From the start to the answer (the pipe's ready deadline).
        pub(crate) answer: Duration,
    }

    impl Default for Limits {
        fn default() -> Self {
            Limits {
                connect: Duration::from_secs(2),
                answer: READY_DEADLINE,
            }
        }
    }

    pub(crate) enum Outcome {
        Open(UdsStream),
        Failed(PenOpenError),
        Fallback,
    }

    fn target_ok(target: &ServiceTarget, service: &str) -> bool {
        valid_service_name(service)
            && target.node_id.len() == 26
            && target
                .node_id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
            && decode_key32(&target.noise_pub).is_some()
    }

    pub(crate) async fn try_open(
        node: &PenNode,
        target: &ServiceTarget,
        service: &str,
        limits: Limits,
    ) -> Outcome {
        let started = tokio::time::Instant::now();
        // The pipe's own checks answer a malformed target, and a folder of the other channel or none (CONTRACT "State
        // folder": the channel is checked before connecting to control.sock).
        if !target_ok(target, service) || node.check_channel().is_err() {
            return Outcome::Fallback;
        }
        let line = serde_json::json!({
            "op": "service.dial",
            "nodeId": target.node_id,
            "noisePub": target.noise_pub,
            "name": service,
        });
        let mut line = line.to_string().into_bytes();
        line.push(b'\n');
        let socket = node.socket_path();
        let connected = tokio::time::timeout(limits.connect, async {
            let mut s = UnixStream::connect(&socket).await?;
            s.write_all(&line).await?;
            Ok::<_, std::io::Error>(s)
        })
        .await;
        // No node, a node that takes no connection now, or a request that did not go out whole: the node opened nothing.
        let Ok(Ok(sock)) = connected else {
            return Outcome::Fallback;
        };
        let mut io = BufReader::new(sock);
        let left = limits.answer.saturating_sub(started.elapsed());
        let answer = match tokio::time::timeout(left, read_answer(&mut io)).await {
            Err(_) => return Outcome::Failed(PenOpenError::Deadline),
            Ok(Err(AnswerError::Ended)) => return Outcome::Fallback,
            Ok(Err(AnswerError::Malformed)) => return Outcome::Failed(PenOpenError::Answer),
            Ok(Ok(a)) => a,
        };
        decide(answer, target, io)
    }

    enum AnswerError {
        /// The node hung up (or the socket failed) before any byte of an answer: it stopped, or took no stream.
        Ended,
        /// Longer than the cap, or cut off after its first byte.
        Malformed,
    }

    /// A socket that ends with part of an answer read is a broken answer, never a fallback.
    fn ended(line: &[u8]) -> AnswerError {
        if line.is_empty() {
            AnswerError::Ended
        } else {
            AnswerError::Malformed
        }
    }

    /// Reads the answer line without reading past its LF: what follows is the stream.
    async fn read_answer(io: &mut BufReader<UnixStream>) -> Result<Vec<u8>, AnswerError> {
        let mut line = Vec::new();
        loop {
            let buf = std::future::poll_fn(|cx| {
                Pin::new(&mut *io)
                    .poll_fill_buf(cx)
                    .map(|r| r.map(<[u8]>::to_vec))
            })
            .await
            .map_err(|_| ended(&line))?;
            if buf.is_empty() {
                return Err(ended(&line));
            }
            let (take, done) = match buf.iter().position(|&c| c == b'\n') {
                Some(lf) => (lf + 1, true),
                None => (buf.len(), false),
            };
            line.extend_from_slice(&buf[..take]);
            Pin::new(&mut *io).consume(take);
            if line.len() > ANSWER_CAP {
                return Err(AnswerError::Malformed);
            }
            if done {
                line.pop();
                return Ok(line);
            }
        }
    }

    fn decide(answer: Vec<u8>, target: &ServiceTarget, io: BufReader<UnixStream>) -> Outcome {
        let Ok(serde_json::Value::Object(a)) = serde_json::from_slice::<serde_json::Value>(&answer)
        else {
            return Outcome::Failed(PenOpenError::Answer);
        };
        let text = |k: &str| a.get(k).and_then(|v| v.as_str());
        match text("t") {
            Some("ready") => {
                if text("nodeId") != Some(target.node_id.as_str())
                    || text("noisePub") != Some(target.noise_pub.as_str())
                {
                    return Outcome::Failed(PenOpenError::Identity);
                }
                let path = text("path").and_then(|p| parse_path_line(p.as_bytes()));
                let (_, path) = tokio::sync::watch::channel(path);
                Outcome::Open(UdsStream::new(io, path))
            }
            Some("failed") | Some("refused") => Outcome::Failed(PenOpenError::Dial(
                text("error").unwrap_or_default().to_owned(),
            )),
            // Its stream slots are full: nothing was opened.
            Some("busy") => Outcome::Fallback,
            // A plain error comes before any dial: an older node's unknown op, or a request it refused.
            None if text("error").is_some() => Outcome::Fallback,
            _ => Outcome::Failed(PenOpenError::Answer),
        }
    }

    /// A stream the node carries on its control connection. Writes go straight to the socket: a frame header, then
    /// the caller's bytes, so every byte reported written is on the socket (nothing waits in a buffer for a flush). A
    /// frame may span several writes; the node reads frames as they arrive.
    pub struct UdsStream {
        io: BufReader<UnixStream>,
        /// The frame header being sent: hdr[hdr_sent..hdr_len] still has to go out.
        hdr: [u8; 4],
        hdr_len: usize,
        hdr_sent: usize,
        /// Stream bytes the current frame still declares.
        left: usize,
        /// The FIN frame was started: nothing more may be written.
        fin: bool,
        path: PathWatch,
    }

    impl UdsStream {
        fn new(io: BufReader<UnixStream>, path: PathWatch) -> UdsStream {
            UdsStream {
                io,
                hdr: [0; 4],
                hdr_len: 0,
                hdr_sent: 0,
                left: 0,
                fin: false,
                path,
            }
        }

        /// A stream on a socket that already carried its answer (tests).
        #[cfg(test)]
        pub(crate) fn from_socket(sock: UnixStream) -> UdsStream {
            let (_, path) = tokio::sync::watch::channel(None);
            UdsStream::new(BufReader::new(sock), path)
        }

        pub(crate) fn path(&self) -> PathWatch {
            self.path.clone()
        }

        fn start_header(&mut self, len: usize) {
            self.hdr = (len as u32).to_be_bytes();
            self.hdr_len = 4;
            self.hdr_sent = 0;
        }

        fn poll_header(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            while self.hdr_sent < self.hdr_len {
                let n = std::task::ready!(
                    Pin::new(self.io.get_mut())
                        .poll_write(cx, &self.hdr[self.hdr_sent..self.hdr_len])
                )?;
                if n == 0 {
                    return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into()));
                }
                self.hdr_sent += n;
            }
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncRead for UdsStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Pin::new(&mut self.io).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for UdsStream {
        fn poll_write(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            data: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let this = self.get_mut();
            if this.fin {
                return Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()));
            }
            if data.is_empty() {
                return Poll::Ready(Ok(0));
            }
            if this.left == 0 {
                let n = data.len().min(MAX_FRAME);
                this.start_header(n);
                this.left = n;
            }
            std::task::ready!(this.poll_header(cx))?;
            let n = data.len().min(this.left);
            let k = std::task::ready!(Pin::new(this.io.get_mut()).poll_write(cx, &data[..n]))?;
            if k == 0 {
                return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into()));
            }
            this.left -= k;
            Poll::Ready(Ok(k))
        }

        fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            let this = self.get_mut();
            std::task::ready!(this.poll_header(cx))?;
            Pin::new(this.io.get_mut()).poll_flush(cx)
        }

        /// Sends the FIN frame: the member gets this side's end, and the node still delivers what the member sends. The
        /// socket itself stays open (a socket end means the stream was dropped); dropping the stream closes it.
        fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            let this = self.get_mut();
            std::task::ready!(this.poll_header(cx))?;
            if !this.fin {
                if this.left > 0 {
                    // A write that declared more bytes than it sent was abandoned: no FIN can follow it.
                    return Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "a frame is unfinished",
                    )));
                }
                this.fin = true;
                this.start_header(0);
            }
            std::task::ready!(this.poll_header(cx))?;
            Pin::new(this.io.get_mut()).poll_flush(cx)
        }
    }
}

#[cfg(all(test, unix))]
#[path = "pen_dial_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "pen_dial_e2e_tests.rs"]
mod e2e_tests;
