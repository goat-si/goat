//! The MagicDNS lookup at Tailscale's resolver (`pen/internal/magicdns/resolve.go`): UDP with a resend every second,
//! TCP when the UDP answer is truncated, one overall timeout, no hosts file, no search list and no fallback server.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::Instant;

use super::Error;
use super::message::{TYPE_A, TYPE_AAAA, answers, build_query, parse_answer, truncated};
use super::name::{QUAD100, valid_name};

/// Bounds one lookup: all its queries, resends and a TCP fallback (`resolve.go:46`).
pub const DEFAULT_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
/// How often an unanswered UDP query is sent again (`resolve.go:48`).
pub const DEFAULT_RETRY: Duration = Duration::from_secs(1);
const MAX_MESSAGE: usize = 65535;

/// The address families a lookup asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// A and AAAA records; both queries must succeed.
    Any,
    /// A records only.
    V4,
    /// AAAA records only.
    V6,
}

/// Maps a dial network ("tcp", "tcp4", "tcp6") to the family it may use (`resolve.go:31`).
pub fn family_of(network: &str) -> Result<Family, Error> {
    match network {
        "tcp" => Ok(Family::Any),
        "tcp4" => Ok(Family::V4),
        "tcp6" => Ok(Family::V6),
        other => Err(Error::Network(other.to_owned())),
    }
}

/// Asks one DNS server, Tailscale's resolver unless `server` says otherwise, for a MagicDNS name's addresses.
#[derive(Debug, Clone, Default)]
pub struct Resolver {
    /// The resolver asked; `None` is `QUAD100`. Only tests point it elsewhere.
    pub server: Option<SocketAddr>,
    /// Bounds one lookup; zero is `DEFAULT_LOOKUP_TIMEOUT`.
    pub timeout: Duration,
    /// The UDP resend interval; zero is `DEFAULT_RETRY`.
    pub retry: Duration,
}

enum Udp {
    Answer(Vec<u8>),
    Truncated,
}

impl Resolver {
    fn server(&self) -> SocketAddr {
        self.server.unwrap_or(QUAD100)
    }

    /// Returns name's addresses for family, A answers before AAAA answers. It fails when name is not a MagicDNS name,
    /// when any query fails, when any A or AAAA record in an answer is outside Tailscale's ranges (`NotTailnet`, which
    /// wins over every other error so a rebinding is never taken for a network error), and when there is no address
    /// at all (`NotFound`).
    pub async fn lookup(&self, name: &str, family: Family) -> Result<Vec<IpAddr>, Error> {
        let canon = valid_name(name).ok_or(Error::InvalidName)?;
        let timeout = if self.timeout.is_zero() {
            DEFAULT_LOOKUP_TIMEOUT
        } else {
            self.timeout
        };
        let deadline = Instant::now() + timeout;
        let bounded = |t: u16| {
            let canon = canon.clone();
            async move {
                tokio::time::timeout_at(deadline, self.query(&canon, t))
                    .await
                    .unwrap_or(Err(Error::Timeout))
            }
        };
        let results = match family {
            Family::Any => {
                let (a, aaaa) = tokio::join!(bounded(TYPE_A), bounded(TYPE_AAAA));
                vec![a, aaaa]
            }
            Family::V4 => vec![bounded(TYPE_A).await],
            Family::V6 => vec![bounded(TYPE_AAAA).await],
        };
        let mut out = Vec::new();
        let mut first_err = None;
        let mut rebinding = None;
        for res in results {
            match res {
                Ok(addrs) => out.extend(addrs),
                Err(e @ Error::NotTailnet(_)) => {
                    rebinding.get_or_insert(e);
                }
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        if let Some(e) = rebinding.or(first_err) {
            return Err(e);
        }
        if out.is_empty() {
            return Err(Error::NotFound);
        }
        Ok(out)
    }

    /// One record type over UDP, and over TCP when the UDP answer is truncated.
    async fn query(&self, name: &str, qtype: u16) -> Result<Vec<IpAddr>, Error> {
        let id: u16 = rand::random();
        let q = build_query(name, qtype, id)?;
        let raw = match self.exchange_udp(&q, id, name, qtype).await? {
            Udp::Answer(raw) => raw,
            Udp::Truncated => self.exchange_tcp(&q).await?,
        };
        parse_answer(&raw, id, name, qtype)
    }

    async fn exchange_udp(&self, q: &[u8], id: u16, name: &str, qtype: u16) -> Result<Udp, Error> {
        let server = self.server();
        let local: SocketAddr = match server {
            SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let sock = UdpSocket::bind(local).await.map_err(Error::Io)?;
        sock.connect(server).await.map_err(Error::Io)?;
        let retry = if self.retry.is_zero() {
            DEFAULT_RETRY
        } else {
            self.retry
        };
        let mut buf = vec![0u8; MAX_MESSAGE];
        loop {
            sock.send(q).await.map_err(Error::Io)?;
            let resend = tokio::time::sleep(retry);
            tokio::pin!(resend);
            loop {
                let n = tokio::select! {
                    _ = &mut resend => break,
                    // An ICMP refusal (nothing listens on 53) or another socket error: no fallback.
                    r = sock.recv(&mut buf) => r.map_err(Error::Io)?,
                };
                let raw = &buf[..n];
                if !answers(raw, id, name, qtype) {
                    // A stray datagram: keep waiting for ours.
                    continue;
                }
                if truncated(raw) {
                    return Ok(Udp::Truncated);
                }
                return Ok(Udp::Answer(raw.to_vec()));
            }
        }
    }

    async fn exchange_tcp(&self, q: &[u8]) -> Result<Vec<u8>, Error> {
        let mut c = TcpStream::connect(self.server()).await.map_err(Error::Io)?;
        let mut framed = Vec::with_capacity(q.len() + 2);
        framed.extend_from_slice(&(q.len() as u16).to_be_bytes());
        framed.extend_from_slice(q);
        c.write_all(&framed).await.map_err(Error::Io)?;
        let mut lb = [0u8; 2];
        c.read_exact(&mut lb).await.map_err(Error::Io)?;
        let mut raw = vec![0u8; u16::from_be_bytes(lb) as usize];
        c.read_exact(&mut raw).await.map_err(Error::Io)?;
        Ok(raw)
    }
}
