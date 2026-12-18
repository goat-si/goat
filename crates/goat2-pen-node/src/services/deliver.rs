//! Local delivery (contract "Local delivery", PENSVC/1): a member's confirmed service stream is handed to the program
//! that holds the name, after a mutual proof over its loopback port.
//!
//! 1. The node connects to `127.0.0.1:<port>` (5 s) and writes `PENSVC/1 <Nd>` LF, `Nd` 32 random bytes.
//! 2. The program answers `<Ng> <A>` LF (exactly 88 bytes, read one byte at a time so nothing past it is consumed),
//!    `A = HMAC-SHA256(key, "<proto>-svc/1 <name>" || Nd || Ng)`; a wrong `A` is refused before anything is said
//!    about the caller.
//! 3. The node commits the delivery to the registration (only while it is still current and the caller still a
//!    member), then writes the identity line `J` and `B = HMAC-SHA256(key, "<proto>-svc/1 pen" || Nd || Ng || J)`.
//!
//! Steps 2 and 3 share one 5 s deadline. The delivery slot (512 by default) is held only until the proof is done; the
//! stream is then spliced like a tcp stream, and the registration's end closes it.
//!
//! Owner: lane P2-E (services). Ports `serveService`, `deliverTo`, `memberLine`, `readLineCap`, `logDelivery`
//! (`pen/internal/daemon/services.go:270-480`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::conn::Link;
use goat2_pen_net::splice::splice;
use goat2_pen_proto::tokens::service::{
    MemberIdentity, member_identity_line, parse_answer, service_challenge_line,
    service_identity_line, service_mac,
};
use goat2_pen_proto::wire::close_code;
use subtle::ConstantTimeEq as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Instant, timeout, timeout_at};

use super::book::{Abort, Book, Reg};
use super::lane::Services;
use crate::runtime::Core;

/// Line 2's cap up to its LF (`answerCap`); a well-formed line 2 is 88 bytes.
pub const ANSWER_CAP: usize = 128;

/// The fixed causes the failure log is rate limited by.
pub mod cause {
    pub const DIAL: &str = "dial";
    pub const DEADLINE: &str = "deadline";
    pub const MALFORMED: &str = "malformed";
    pub const PROOF: &str = "proof";
    pub const REPLACED: &str = "replaced";
}

/// A failed delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryError {
    pub cause: &'static str,
    pub error: String,
}

impl std::fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.cause, self.error)
    }
}

fn failed(cause: &'static str, error: impl std::fmt::Display) -> DeliveryError {
    DeliveryError {
        cause,
        error: error.to_string(),
    }
}

/// `ioCause`: a timeout is `deadline`, any other failed read or write `malformed`.
fn io_cause<T>(
    r: Result<std::io::Result<T>, tokio::time::error::Elapsed>,
) -> Result<T, DeliveryError> {
    match r {
        Err(_) => Err(failed(cause::DEADLINE, "i/o timeout")),
        Ok(Err(e)) => Err(failed(cause::MALFORMED, e)),
        Ok(Ok(v)) => Ok(v),
    }
}

/// Reads one line, LF included, of at most `cap` bytes, one byte at a time so nothing past it is consumed.
async fn read_line_cap(
    c: &mut TcpStream,
    cap: usize,
    deadline: Instant,
) -> Result<Vec<u8>, DeliveryError> {
    let mut line = Vec::with_capacity(cap);
    while line.len() < cap {
        let b = io_cause(timeout_at(deadline, c.read_u8()).await)?;
        line.push(b);
        if b == b'\n' {
            return Ok(line);
        }
    }
    Err(failed(cause::MALFORMED, "line over its cap"))
}

impl Services {
    /// `serveService`: delivers a member's confirmed service stream for `name` (its Noise key `remote_noise`,
    /// base64url) to the program holding the name and splices it. Lane P2-D calls this for every accepted session
    /// of stream kind `service` and passes the session's metered link; it closes the session 4429 when every
    /// delivery slot is taken and 4404 when no program holds the name or the delivery fails.
    pub async fn serve_stream(
        &self,
        core: &Arc<Core>,
        name: &str,
        remote_noise: &str,
        link: Arc<dyn Link>,
    ) {
        let Ok(slot) = Arc::clone(&self.deliveries).try_acquire_owned() else {
            link.close(close_code::CAPS).await;
            return;
        };
        let Some(reg) = self.book.lookup(name) else {
            link.close(close_code::OFFLINE).await;
            return;
        };
        let (tx, mut aborted) = watch::channel(false);
        let (mut tcp, commit) = match self
            .deliver_to(core, &reg, remote_noise, Arc::new(tx), &mut aborted)
            .await
        {
            Ok(d) => d,
            Err(e) => {
                self.log_delivery(core, &reg, &e);
                link.close(close_code::OFFLINE).await;
                return;
            }
        };
        drop(slot);
        // The registration's end wins over the splice at every poll: nothing reaches a retired program.
        let result = {
            let (r, w) = tcp.split();
            tokio::select! {
                biased;
                _ = aborted.wait_for(|a| *a) => None,
                res = splice(&*link, r, w, true) => Some(res),
            }
        };
        drop(commit);
        match result {
            // the registration ended: its deliveries close
            None => link.close(close_code::OFFLINE).await,
            // as in serveTCP: the program reads a reset, not a clean end, when the caller's stream stopped short of
            // its FIN
            Some(Err(e)) if !e.delivered => {
                let _ = socket2::SockRef::from(&tcp).set_linger(Some(Duration::ZERO));
            }
            Some(_) => {}
        }
    }

    /// `deliverTo` for a member: the connection committed to `reg` after line 3, and its commit (dropping it
    /// uncommits). `abort` is what the registration's end sends; `aborted` watches it.
    pub(crate) async fn deliver_to<'a>(
        &'a self,
        core: &Core,
        reg: &Arc<Reg>,
        remote_noise: &str,
        abort: Abort,
        aborted: &mut watch::Receiver<bool>,
    ) -> Result<(TcpStream, Committed<'a>), DeliveryError> {
        let addr = SocketAddr::from(([127, 0, 0, 1], reg.port));
        let mut c = match timeout(self.limits.delivery_dial, TcpStream::connect(addr)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => return Err(failed(cause::DIAL, e)),
            Err(_) => return Err(failed(cause::DIAL, "i/o timeout")),
        };
        let deadline = Instant::now() + self.limits.delivery_answer;
        let nd: [u8; 32] = rand::random();
        io_cause(
            timeout_at(
                deadline,
                c.write_all(service_challenge_line(&nd).as_bytes()),
            )
            .await,
        )?;
        let line = read_line_cap(&mut c, ANSWER_CAP, deadline).await?;
        let Some((ng, a)) = parse_answer(&line) else {
            return Err(failed(cause::MALFORMED, "line 2 is not <Ng> <A>"));
        };
        let proto = core.channel().proto();
        let want = service_mac(
            &*reg.key,
            &format!("{proto}-svc/1 {}", reg.name),
            &[&nd, &ng],
        );
        if !bool::from(want.ct_eq(&a)) {
            return Err(failed(
                cause::PROOF,
                "the program's answer does not prove the registered key",
            ));
        }
        let ended = || {
            failed(
                cause::REPLACED,
                "the registration ended during the delivery",
            )
        };
        let Some(key) = self.book.commit(reg, abort) else {
            return Err(ended());
        };
        let commit = Committed {
            book: &self.book,
            reg: Arc::clone(reg),
            key,
        };
        let j = member_line(core, remote_noise, &reg.name)?;
        let b = service_mac(
            &*reg.key,
            &format!("{proto}-svc/1 pen"),
            &[&nd, &ng, j.as_bytes()],
        );
        // line 3 names the caller: never once the registration ended
        if *aborted.borrow() {
            return Err(ended());
        }
        let line3 = service_identity_line(j.as_bytes(), &b);
        let written = tokio::select! {
            biased;
            _ = aborted.wait_for(|a| *a) => return Err(ended()),
            r = timeout_at(deadline, c.write_all(&line3)) => r,
        };
        io_cause(written)?;
        Ok((c, commit))
    }

    /// `logDelivery`: at most once a minute per cause.
    fn log_delivery(&self, core: &Core, reg: &Reg, e: &DeliveryError) {
        if self.book.should_log(e.cause, core.now_ms()) {
            core.log(&format!(
                "service {}: delivery failed ({e}); is the program on port {} the one that registered it?",
                reg.name, reg.port
            ));
        }
    }
}

/// `memberLine`: the caller as the view holds it now, after the commit and before line 3.
fn member_line(core: &Core, remote_noise: &str, name: &str) -> Result<String, DeliveryError> {
    let v = core.view();
    let Some(caller) = v.member_by_noise(remote_noise) else {
        return Err(failed(cause::REPLACED, "the caller is no longer a member"));
    };
    let id = MemberIdentity {
        node_id: &caller.node_id,
        sign_pub: &caller.sign_pub,
        noise_pub: &caller.noise_pub,
        name: &caller.name,
    };
    member_identity_line(&v.mesh_id, &core.keys().node_id, &id, name).ok_or_else(|| {
        failed(
            cause::MALFORMED,
            "an identifier, key or name is outside its alphabet",
        )
    })
}

/// A delivery committed to its registration; dropping it uncommits (whichever way the delivery ends).
pub(crate) struct Committed<'a> {
    book: &'a Book,
    reg: Arc<Reg>,
    key: u64,
}

impl Drop for Committed<'_> {
    fn drop(&mut self) {
        self.book.uncommit(&self.reg, self.key);
    }
}
