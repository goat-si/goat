//! The pinned MagicDNS dial (`pen/internal/magicdns/dial.go`): resolve at the tailnet's resolver, check every address
//! again, connect only to those IP literals, and run TLS with the MagicDNS name as SNI and certificate name.

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::{self, pki_types::ServerName};

use super::Error;
use super::name::{join_host_port, split_host_port, tailnet, valid_name};
use super::resolve::{Family, Resolver, family_of};

/// Bounds one connect attempt to one resolved address (`dial.go:13`).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Replaces the lookup at Quad100 (tests). Its answers are checked again before any dial.
pub type LookupFn =
    Arc<dyn Fn(String, Family) -> BoxFuture<Result<Vec<IpAddr>, Error>> + Send + Sync>;

/// Replaces the TCP connect (tests). It is only ever given a checked tailnet IP and port.
pub type ConnectFn =
    Arc<dyn Fn(Family, SocketAddr) -> BoxFuture<io::Result<TcpStream>> + Send + Sync>;

/// Resolves MagicDNS names at the tailnet's resolver and connects to the checked tailnet address.
#[derive(Clone, Default)]
pub struct Dialer {
    /// Replaces `Resolver::default().lookup`.
    pub lookup: Option<LookupFn>,
    /// Replaces `TcpStream::connect`.
    pub connect: Option<ConnectFn>,
    /// Bounds one connect attempt; zero is `DEFAULT_CONNECT_TIMEOUT`.
    pub connect_timeout: Duration,
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dialer")
            .field("lookup", &self.lookup.is_some())
            .field("connect", &self.connect.is_some())
            .field("connect_timeout", &self.connect_timeout)
            .finish()
    }
}

/// Every address must be a tailnet address of the family asked for; none at all is `NotFound` (`dial.go:48`).
fn check_addrs(addrs: &[IpAddr], family: Family) -> Result<(), Error> {
    if addrs.is_empty() {
        return Err(Error::NotFound);
    }
    for &a in addrs {
        if !tailnet(a) {
            return Err(Error::NotTailnet(a));
        }
        let v4 = a.to_canonical().is_ipv4();
        if family == Family::V4 && !v4 || family == Family::V6 && v4 {
            return Err(Error::Family(a));
        }
    }
    Ok(())
}

impl Dialer {
    /// Returns name's tailnet addresses for family, each checked against Tailscale's ranges here too, whatever the
    /// lookup answered.
    pub async fn resolve(&self, name: &str, family: Family) -> Result<Vec<IpAddr>, Error> {
        let canon = valid_name(name).ok_or(Error::InvalidName)?;
        let addrs = match &self.lookup {
            Some(lookup) => lookup(canon, family).await?,
            None => Resolver::default().lookup(&canon, family).await?,
        };
        check_addrs(&addrs, family)?;
        Ok(addrs)
    }

    /// Resolves address's MagicDNS name ("<name>:<port>") and connects to the first of its tailnet addresses that
    /// answers.
    pub async fn dial(&self, network: &str, address: &str) -> Result<TcpStream, Error> {
        let family = family_of(network)?;
        let (name, port) = split_host_port(address)?;
        let addrs = self.resolve(&name, family).await?;
        self.dial_addrs(family, &addrs, port).await
    }

    /// A dial function for one resolution: it connects only to addrs (checked again) at port, and only when asked for
    /// exactly name:port, so a second request through it reaches the same checked addresses and never resolves the
    /// name again (`dial.go:84`).
    pub fn pinned(&self, name: &str, port: u16, addrs: &[IpAddr]) -> Pinned {
        let canon = valid_name(name);
        let want = join_host_port(canon.as_deref().unwrap_or(""), port);
        Pinned {
            dialer: self.clone(),
            valid: canon.is_some(),
            want,
            addrs: addrs.to_vec(),
        }
    }

    async fn dial_addrs(
        &self,
        family: Family,
        addrs: &[IpAddr],
        port: u16,
    ) -> Result<TcpStream, Error> {
        let timeout = if self.connect_timeout.is_zero() {
            DEFAULT_CONNECT_TIMEOUT
        } else {
            self.connect_timeout
        };
        let mut errs = Vec::new();
        for &a in addrs {
            if !tailnet(a) {
                return Err(Error::NotTailnet(a));
            }
            let target = SocketAddr::new(a.to_canonical(), port);
            let attempt = async {
                match &self.connect {
                    Some(connect) => connect(family, target).await,
                    None => TcpStream::connect(target).await,
                }
            };
            match tokio::time::timeout(timeout, attempt).await {
                Ok(Ok(c)) => return Ok(c),
                Ok(Err(e)) => errs.push(e),
                Err(_) => errs.push(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("dial {target}: i/o timeout"),
                )),
            }
        }
        Err(Error::Dial(errs))
    }

    /// Dials address's MagicDNS name pinned (`dial`) and runs a TLS handshake whose SNI and certificate name are the
    /// MagicDNS name, never the IP. `config` `None` verifies against the Mozilla roots of `webpki-roots` with TLS 1.2
    /// as the minimum (Go's default config uses the system roots). A `server_name` other than the dialed name is
    /// refused. The connection is closed when the handshake fails (`dial.go:157`).
    pub async fn dial_tls(
        &self,
        network: &str,
        address: &str,
        config: Option<Arc<rustls::ClientConfig>>,
        server_name: Option<&str>,
    ) -> Result<TlsStream<TcpStream>, Error> {
        let (name, _) = split_host_port(address)?;
        if let Some(sn) = server_name.filter(|s| !s.is_empty())
            && valid_name(sn).as_deref() != Some(name.as_str())
        {
            return Err(Error::ServerName(sn.to_owned(), name));
        }
        let config = match config {
            // Go always sends the MagicDNS name as SNI (dial.go:171), so a caller's config cannot turn it off.
            Some(c) if !c.enable_sni => {
                let mut c = (*c).clone();
                c.enable_sni = true;
                Arc::new(c)
            }
            Some(c) => c,
            None => default_tls_config()?,
        };
        let sni = ServerName::try_from(name.clone()).map_err(|_| Error::InvalidName)?;
        let raw = self.dial(network, address).await?;
        tokio_rustls::TlsConnector::from(config)
            .connect(sni, raw)
            .await
            .map_err(Error::Tls)
    }
}

/// The TLS client config with the Mozilla roots, the ring provider, and TLS 1.2 and 1.3.
pub(crate) fn default_tls_config() -> Result<Arc<rustls::ClientConfig>, Error> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[allow(deprecated)]
    // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(io::Error::other(e)))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The dial function `Dialer::pinned` returns.
#[derive(Debug, Clone)]
pub struct Pinned {
    dialer: Dialer,
    valid: bool,
    want: String,
    addrs: Vec<IpAddr>,
}

impl Pinned {
    /// Connects to the pinned addresses of the family network allows; any other address than the pinned name:port is
    /// refused.
    pub async fn dial(&self, network: &str, address: &str) -> Result<TcpStream, Error> {
        let family = family_of(network)?;
        let asked = split_host_port(address)
            .ok()
            .map(|(n, p)| join_host_port(&n, p));
        if !self.valid || asked.as_deref() != Some(self.want.as_str()) {
            return Err(Error::NotPinned(address.to_owned(), self.want.clone()));
        }
        let port = split_host_port(address)?.1;
        let usable: Vec<IpAddr> = self
            .addrs
            .iter()
            .copied()
            .filter(|a| {
                let v4 = a.to_canonical().is_ipv4();
                family == Family::Any || family == Family::V4 && v4 || family == Family::V6 && !v4
            })
            .collect();
        check_addrs(&usable, family)?;
        self.dialer.dial_addrs(family, &usable, port).await
    }
}
