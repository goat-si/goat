//! The program side of a Pen 2 local delivery over one accepted loopback connection: line 1 in, line 2
//! out, line 3 in, all within 3 s of accept (pen/protocol/CONTRACT.md "Local delivery", rules for the
//! program). Ported from v1 `apps/server/src/pen/penHandshake.ts:29-111` (lineReader, proveDelivery) @
//! 916b5ccc1b2; v1 left the 3 s deadline to its caller, here it is part of the proof.

use std::time::Duration;

use rand::RngCore as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use super::home::PenChannel;
use super::key::ServiceKey;
use super::service::{
    SERVICE_LINE1_CAP, SERVICE_LINE3_CAP, ServiceIdentity, ServiceLineError, ServicePin,
    parse_service_hello, service_answer, verify_service_identity,
};

/// From accept to a verified line 3 (CONTRACT "Local delivery": 3 s).
pub const DELIVERY_DEADLINE: Duration = Duration::from_secs(3);

/// What this program registered and pinned: the channel, its registration key K and service name, and
/// the mesh id and node id of its machine's node.
#[derive(Debug, Clone)]
pub struct DeliveryPin {
    pub channel: PenChannel,
    pub key: ServiceKey,
    pub name: String,
    pub mesh: String,
    pub self_id: String,
}

/// A delivery that proved K both ways: who calls, and the caller's first stream bytes that arrived
/// with line 3 (penHandshake.ts:67-74 release).
#[derive(Debug)]
pub struct ProvenDelivery {
    pub identity: ServiceIdentity,
    pub rest: Vec<u8>,
}

/// Why a delivery was refused. The caller closes the connection with no reply.
#[derive(Debug, thiserror::Error)]
pub enum ProofError {
    #[error("no verified line 3 within 3 s")]
    Deadline,
    #[error("the node closed the connection mid-handshake")]
    Closed,
    #[error("{0}")]
    Line(#[from] ServiceLineError),
    #[error("delivery connection: {0}")]
    Io(#[from] std::io::Error),
}

/// Proves one delivery with a fresh Ng (penHandshake.ts:81-111). `accepted` is when the connection was
/// accepted: the 3 s run from there, however late this is first polled (review of 37a4ab2d923, P2 1).
pub async fn prove_delivery<S>(
    stream: &mut S,
    pin: &DeliveryPin,
    accepted: tokio::time::Instant,
) -> Result<ProvenDelivery, ProofError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut ng = [0u8; 32];
    rand::rng().fill_bytes(&mut ng);
    prove_with_nonce(stream, pin, ng, accepted).await
}

pub(crate) async fn prove_with_nonce<S>(
    stream: &mut S,
    pin: &DeliveryPin,
    ng: [u8; 32],
    accepted: tokio::time::Instant,
) -> Result<ProvenDelivery, ProofError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let deadline = accepted + DELIVERY_DEADLINE;
    tokio::time::timeout_at(deadline, prove(stream, pin, ng, deadline))
        .await
        .map_err(|_| ProofError::Deadline)?
}

/// Timeout polls the proof before its timer, so input that is already buffered could finish a proof after
/// the deadline; the proof checks the clock itself before line 2 and before it accepts line 3 (review of
/// ccb58c68718, P2).
fn before(deadline: tokio::time::Instant) -> Result<(), ProofError> {
    if tokio::time::Instant::now() >= deadline {
        return Err(ProofError::Deadline);
    }
    Ok(())
}

async fn prove<S>(
    stream: &mut S,
    pin: &DeliveryPin,
    ng: [u8; 32],
    deadline: tokio::time::Instant,
) -> Result<ProvenDelivery, ProofError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buf = Vec::with_capacity(SERVICE_LINE3_CAP);
    let line1 = read_line(stream, &mut buf, SERVICE_LINE1_CAP).await?;
    let nd = parse_service_hello(&line1)?;
    before(deadline)?;
    stream
        .write_all(&service_answer(pin.channel, &pin.key, &pin.name, &nd, &ng))
        .await?;
    let line3 = read_line(stream, &mut buf, SERVICE_LINE3_CAP).await?;
    let identity = verify_service_identity(
        &line3,
        &ServicePin {
            channel: pin.channel,
            key: &pin.key,
            name: &pin.name,
            nd,
            ng,
            mesh: &pin.mesh,
            self_id: &pin.self_id,
        },
    )?;
    // after verifying, so no step can carry the proof past the deadline (review of 045623595e5, P2 2)
    before(deadline)?;
    Ok(ProvenDelivery {
        identity,
        rest: buf,
    })
}

/// One LF-terminated line of at most `cap` bytes (LF included) from `buf` and then the stream; what
/// follows the line stays in `buf` (penHandshake.ts:29-77). Reads are bounded so `buf` never holds more
/// than the cap plus one read.
async fn read_line<S>(stream: &mut S, buf: &mut Vec<u8>, cap: usize) -> Result<Vec<u8>, ProofError>
where
    S: AsyncRead + Unpin,
{
    let mut chunk = [0u8; 1024];
    loop {
        if let Some(lf) = buf.iter().position(|&c| c == b'\n') {
            if lf >= cap {
                return Err(ServiceLineError::OverCap.into());
            }
            let rest = buf.split_off(lf + 1);
            return Ok(std::mem::replace(buf, rest));
        }
        if buf.len() >= cap {
            return Err(ServiceLineError::OverCap.into());
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(ProofError::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[cfg(test)]
#[path = "proof_tests.rs"]
mod tests;
