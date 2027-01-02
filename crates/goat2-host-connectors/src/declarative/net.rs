//! The one way a declarative connector reaches the network.
//!
//! A name is looked up once, every address it gives is checked, and the client is pinned to those addresses, so a second
//! DNS answer cannot move the request. No proxy is used and no redirect is followed, so a credential only ever
//! reaches the host of the definition.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_host_gateway::gateway::outbound_webhooks::NetGuard;
use url::Host;

pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const USER_AGENT: &str = "GOAT2-Connectors/1";

/// Turns a host name into addresses. Tests replace it.
#[async_trait]
pub trait Lookup: Send + Sync {
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>>;
}

struct SystemLookup;

#[async_trait]
impl Lookup for SystemLookup {
    async fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }
}

/// Why a request was not sent or gave no answer. The text never holds the address or a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("GOAT does not call this address. Only public https addresses are allowed.")]
    AddressRefused,
    #[error("The address of the service could not be found.")]
    NameNotFound,
    #[error("The request could not be built.")]
    Invalid,
    #[error("The request is larger than 1 MiB.")]
    RequestTooLarge,
    #[error("The service could not be reached.")]
    Unreachable,
    #[error("The service did not answer in time.")]
    TimedOut,
    #[error("The answer is larger than 4 MiB.")]
    ResponseTooLarge,
}

impl NetError {
    pub fn code(self) -> &'static str {
        match self {
            Self::AddressRefused => "address_refused",
            Self::NameNotFound => "name_not_found",
            Self::Invalid => "invalid_request",
            Self::RequestTooLarge => "request_too_large",
            Self::Unreachable => "unreachable",
            Self::TimedOut => "timed_out",
            Self::ResponseTooLarge => "response_too_large",
        }
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// A request that passed every check. Nothing has been sent yet.
pub struct Outgoing {
    client: reqwest::Client,
    request: reqwest::Request,
}

/// The address rules and limits.
#[derive(Clone)]
pub struct Network {
    guard: NetGuard,
    lookup: Arc<dyn Lookup>,
    connect_timeout: Duration,
    total_timeout: Duration,
    /// Requests to this host go to a test server on this machine.
    #[cfg(any(test, feature = "test-support"))]
    stand_in: Option<(String, u16)>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            guard: NetGuard::strict(),
            lookup: Arc::new(SystemLookup),
            connect_timeout: Duration::from_secs(10),
            total_timeout: Duration::from_secs(30),
            #[cfg(any(test, feature = "test-support"))]
            stand_in: None,
        }
    }
}

impl Network {
    /// Test servers on this machine, everything else still refused.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test_servers() -> Self {
        Self {
            guard: NetGuard::isolated_test_loopback(),
            ..Self::default()
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_lookup(mut self, lookup: Arc<dyn Lookup>) -> Self {
        self.lookup = lookup;
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_total_timeout(mut self, total: Duration) -> Self {
        self.total_timeout = total;
        self
    }

    /// Lets a definition with a fixed address talk to a test server on this machine.
    #[cfg(any(test, feature = "test-support"))]
    pub fn standing_in_for(mut self, host: &str, port: u16) -> Self {
        self.stand_in = Some((host.to_owned(), port));
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    fn stand_in_for(&self, url: url::Url) -> url::Url {
        match &self.stand_in {
            Some((host, port)) if url.host_str() == Some(host) => {
                let tail = url
                    .as_str()
                    .split_once(host.as_str())
                    .map_or("", |(_, tail)| tail);
                url::Url::parse(&format!("http://127.0.0.1:{port}{tail}")).unwrap_or(url)
            }
            _ => url,
        }
    }

    pub fn guard(&self) -> &NetGuard {
        &self.guard
    }

    /// Looks the host up and checks every address. One refused address refuses the host.
    pub async fn addresses(&self, url: &url::Url) -> Result<(String, Vec<SocketAddr>), NetError> {
        let url = self
            .guard
            .validate_url(url.as_str())
            .map_err(|_| NetError::AddressRefused)?;
        let port = url.port_or_known_default().ok_or(NetError::Invalid)?;
        let (host, found) = match url.host() {
            Some(Host::Ipv4(ip)) => (ip.to_string(), vec![SocketAddr::new(IpAddr::V4(ip), port)]),
            Some(Host::Ipv6(ip)) => (ip.to_string(), vec![SocketAddr::new(IpAddr::V6(ip), port)]),
            Some(Host::Domain(name)) => {
                let found = tokio::time::timeout(DNS_TIMEOUT, self.lookup.lookup(name, port))
                    .await
                    .map_err(|_| NetError::NameNotFound)?
                    .map_err(|_| NetError::NameNotFound)?;
                (name.to_owned(), found)
            }
            None => return Err(NetError::Invalid),
        };
        if found.is_empty() {
            return Err(NetError::NameNotFound);
        }
        let refused = |ip| self.guard.check_ip(ip).is_err() || is_translated_or_tunnelled(ip);
        if found.iter().any(|addr| refused(addr.ip())) {
            return Err(NetError::AddressRefused);
        }
        Ok((host, found))
    }

    /// Checks the address and builds the request.
    pub async fn prepare(
        &self,
        method: reqwest::Method,
        url: url::Url,
        headers: reqwest::header::HeaderMap,
        body: Option<Vec<u8>>,
    ) -> Result<Outgoing, NetError> {
        if body.as_ref().is_some_and(|b| b.len() > MAX_REQUEST_BYTES) {
            return Err(NetError::RequestTooLarge);
        }
        #[cfg(any(test, feature = "test-support"))]
        let url = self.stand_in_for(url);
        let (host, addresses) = self.addresses(&url).await?;
        let client = goat2_host_kit::outbound::hardened_client_builder_for(&url, None)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .https_only(!self.guard.allows_http())
            .connect_timeout(self.connect_timeout)
            .timeout(self.total_timeout)
            .user_agent(USER_AGENT)
            .resolve_to_addrs(&host, &addresses)
            .build()
            .map_err(|_| NetError::Invalid)?;
        let changes = method != reqwest::Method::GET;
        let mut request = client.request(method, url).headers(headers);
        if let Some(body) = body {
            request = request.body(body);
        } else if changes {
            // Some services refuse a POST that does not say it is empty.
            request = request.header(reqwest::header::CONTENT_LENGTH, "0");
        }
        let request = request.build().map_err(|_| NetError::Invalid)?;
        Ok(Outgoing { client, request })
    }
}

impl Outgoing {
    /// Sends the request once and reads the answer up to the limit.
    pub async fn send(self) -> Result<Answer, NetError> {
        let req_url = self.request.url().clone();
        let failed = |e: reqwest::Error| {
            let _ = goat2_host_kit::outbound::observe_reqwest_error(&req_url, &e, None);
            if e.is_timeout() {
                NetError::TimedOut
            } else {
                NetError::Unreachable
            }
        };
        let mut response = self.client.execute(self.request).await.map_err(failed)?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if response
            .content_length()
            .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
        {
            return Err(NetError::ResponseTooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err(NetError::ResponseTooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Answer {
            status,
            content_type,
            body,
        })
    }
}

/// IPv6 ranges that carry an IPv4 address, or lead through a tunnel, and that [NetGuard] does not know: 6to4, Teredo,
/// IPv4-translated, local NAT64, discard-only, benchmarking and ORCHIDv2.
fn is_translated_or_tunnelled(ip: IpAddr) -> bool {
    let IpAddr::V6(v6) = ip else {
        return false;
    };
    let s = v6.segments();
    s[0] == 0x2002
        || (s[0] == 0x2001 && (s[1] == 0 || (s[1] == 2 && s[2] == 0) || (s[1] & 0xfff0) == 0x20))
        || (s[..4] == [0, 0, 0, 0] && s[4] == 0xffff && s[5] == 0)
        || (s[0] == 0x64 && s[1] == 0xff9b)
        || (s[0] == 0x100 && s[1..4] == [0, 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Scripted(Mutex<Vec<Vec<&'static str>>>);

    #[async_trait]
    impl Lookup for Scripted {
        async fn lookup(&self, _host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
            let mut answers = self.0.lock().unwrap();
            assert!(!answers.is_empty(), "looked up more often than expected");
            Ok(answers
                .remove(0)
                .into_iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), port))
                .collect())
        }
    }

    fn network(answers: Vec<Vec<&'static str>>) -> Network {
        Network::default().with_lookup(Arc::new(Scripted(Mutex::new(answers))))
    }

    async fn check(network: &Network, url: &str) -> Result<Vec<SocketAddr>, NetError> {
        network
            .addresses(&url::Url::parse(url).unwrap())
            .await
            .map(|(_, a)| a)
    }

    /// The same ranges the sign-in guard refuses (goat2-host-mcp, oauth/net_guard.rs).
    #[tokio::test]
    async fn only_public_addresses_pass() {
        let network = network(Vec::new());
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "192.0.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fec0::1",
            "fc00::1",
            "fd00:ec2::254",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:1.1.1.1",
            "::7f00:1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::1",
            "2002:7f00:1::",
            "2002:0808:0808::1",
            "2001::1",
            "2001:2::1",
            "2001:20::1",
            "2001:db8::1",
            "::ffff:0:7f00:1",
            "100::1",
        ] {
            let url = if ip.contains(':') {
                format!("https://[{ip}]/")
            } else {
                format!("https://{ip}/")
            };
            assert_eq!(
                check(&network, &url).await,
                Err(NetError::AddressRefused),
                "{ip}"
            );
        }
        for url in [
            "http://1.1.1.1/",
            "https://user:pw@1.1.1.1/",
            "https://localhost/",
            "https://a.localhost/",
            "https://metadata.google.internal/",
            "https://printer.local/",
            "https://2130706433/",
            "https://0x7f.1/",
        ] {
            assert_eq!(
                check(&network, url).await,
                Err(NetError::AddressRefused),
                "{url}"
            );
        }
        assert!(check(&network, "https://1.1.1.1/").await.is_ok());
        assert!(
            check(&network, "https://[2606:4700:4700::1111]/")
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn one_private_address_refuses_the_name() {
        let network = network(vec![
            vec!["1.1.1.1", "10.0.0.5"],
            vec!["::ffff:10.0.0.5"],
            vec![],
        ]);
        let url = "https://service.example.com/";
        assert_eq!(check(&network, url).await, Err(NetError::AddressRefused));
        assert_eq!(check(&network, url).await, Err(NetError::AddressRefused));
        assert_eq!(check(&network, url).await, Err(NetError::NameNotFound));
    }

    /// DNS rebinding: the name is looked up once, and the request goes to the address that was checked.
    #[tokio::test]
    async fn the_request_goes_to_the_checked_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0; 2048];
            let n = socket.read(&mut buffer).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .await
                .unwrap();
            String::from_utf8_lossy(&buffer[..n]).into_owned()
        });
        // A second lookup would panic in the scripted answers.
        let network = Network::for_test_servers()
            .with_lookup(Arc::new(Scripted(Mutex::new(vec![vec!["127.0.0.1"]]))));
        let url = url::Url::parse(&format!("http://service.example.com:{port}/x")).unwrap();
        let outgoing = network
            .prepare(reqwest::Method::POST, url, Default::default(), None)
            .await
            .unwrap();
        assert_eq!(outgoing.send().await.unwrap().status, 200);
        let seen = served.await.unwrap().to_ascii_lowercase();
        assert!(seen.contains("host: service.example.com"), "{seen}");
        assert!(seen.contains("content-length: 0"), "{seen}");
    }
}
